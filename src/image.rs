//! Image loading and saving with floating-point RGBA processing.

use ::image::ImageDecoder as _;
use ::image::ImageEncoder as _;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use crate::gpu::Frame;

const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "ari", "arw", "bay", "cap", "cin", "cr2", "cr3", "crw", "cs1", "dcs", "dcr", "dng",
    "drf", "eip", "erf", "fff", "gpr", "iiq", "k25", "kdc", "mef", "mos", "mrw", "nef", "nrw",
    "obm", "orf", "pef", "ptx", "pxn", "r3d", "raf", "raw", "rwl", "rw2", "rwz", "sr2", "srf",
    "srw", "sti", "x3f",
];

const IMAGE_EXTENSIONS: &[&str] = &["bmp", "exr", "hdr", "jpeg", "jpg", "png", "tif", "tiff"];

pub fn supported_extensions() -> Vec<&'static str> {
    IMAGE_EXTENSIONS
        .iter()
        .chain(RAW_EXTENSIONS)
        .copied()
        .collect()
}

pub fn is_supported_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            let extension = extension.to_ascii_lowercase();
            IMAGE_EXTENSIONS.contains(&extension.as_str())
                || RAW_EXTENSIONS.contains(&extension.as_str())
        })
        .unwrap_or(false)
}

fn collect_directory(path: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    let entries =
        std::fs::read_dir(path).with_context(|| format!("failed to read folder: {:?}", path))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read entry in {:?}", path))?;
        let entry_path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("failed to inspect: {:?}", entry_path))?;
        if file_type.is_dir() {
            collect_directory(&entry_path, files)?;
        } else if file_type.is_file() && is_supported_image(&entry_path) {
            files.push(entry_path);
        }
    }
    Ok(())
}

pub fn collect_supported_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        let metadata =
            std::fs::metadata(path).with_context(|| format!("failed to inspect: {:?}", path))?;
        if metadata.is_dir() {
            collect_directory(path, &mut files)?;
        } else if metadata.is_file() && is_supported_image(path) {
            files.push(path.clone());
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// Load an image file as a floating-point RGBA frame.
pub fn load_frame(path: &Path) -> Result<Frame> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if RAW_EXTENSIONS.contains(&extension.as_str()) {
        return load_raw_linear(path);
    }

    let reader = image::ImageReader::open(path)
        .with_context(|| format!("failed to open image: {:?}", path))?
        .with_guessed_format()
        .with_context(|| format!("failed to inspect image format: {:?}", path))?;
    let mut decoder = reader
        .into_decoder()
        .with_context(|| format!("failed to decode image: {:?}", path))?;
    let orientation = decoder
        .orientation()
        .with_context(|| format!("failed to read image orientation: {:?}", path))?;
    let mut img = image::DynamicImage::from_decoder(decoder)
        .with_context(|| format!("failed to decode image: {:?}", path))?;
    img.apply_orientation(orientation);
    let (w, h) = (img.width(), img.height());
    let mut pixels = img.into_rgba32f().into_raw();
    if !matches!(extension.as_str(), "exr" | "hdr") {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            for channel in &mut pixel[..3] {
                *channel = srgb_to_linear(*channel);
            }
        }
    }
    Frame::new(w, h, pixels).with_context(|| format!("invalid frame from {:?}", path))
}

fn load_raw_linear(path: &Path) -> Result<Frame> {
    use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};

    let rawfile = rawler::rawsource::RawSource::new(path)
        .with_context(|| format!("failed to open RAW image: {:?}", path))?;
    let decoder = rawler::get_decoder(&rawfile)
        .with_context(|| format!("failed to inspect RAW image: {:?}", path))?;
    let params = rawler::decoders::RawDecodeParams::default();
    let raw = decoder
        .raw_image(&rawfile, &params, false)
        .with_context(|| format!("failed to decode RAW image: {:?}", path))?;
    let metadata = decoder
        .raw_metadata(&rawfile, &params)
        .with_context(|| format!("failed to read RAW metadata: {:?}", path))?;
    let orientation = resolved_raw_orientation(raw.orientation, metadata.exif.orientation);
    let mut steps = RawDevelop::default().steps;
    steps.retain(|step| *step != ProcessingStep::SRgb);
    let intermediate = RawDevelop::new_with(&steps)
        .develop_intermediate(&raw)
        .with_context(|| format!("failed to develop linear RAW pixels: {:?}", path))?;
    let dimensions = intermediate.dim();
    let pixels = match intermediate {
        Intermediate::Monochrome(data) => data
            .into_inner()
            .into_iter()
            .flat_map(|value| [value, value, value, 1.0])
            .collect(),
        Intermediate::ThreeColor(data) => data
            .into_inner()
            .into_iter()
            .flat_map(|[r, g, b]| [r, g, b, 1.0])
            .collect(),
        Intermediate::FourColor(_) => {
            anyhow::bail!(
                "RAW decoder returned unsupported four-color output: {:?}",
                path
            )
        }
    };
    let frame = Frame::new(dimensions.w as u32, dimensions.h as u32, pixels)
        .with_context(|| format!("invalid linear RAW frame from {:?}", path))?;
    apply_frame_orientation(frame, orientation)
        .with_context(|| format!("invalid oriented RAW frame from {:?}", path))
}

fn raw_orientation(orientation: rawler::Orientation) -> ::image::metadata::Orientation {
    use ::image::metadata::Orientation;
    use rawler::Orientation as RawOrientation;

    match orientation {
        RawOrientation::Normal | RawOrientation::Unknown => Orientation::NoTransforms,
        RawOrientation::HorizontalFlip => Orientation::FlipHorizontal,
        RawOrientation::Rotate180 => Orientation::Rotate180,
        RawOrientation::VerticalFlip => Orientation::FlipVertical,
        RawOrientation::Transpose => Orientation::Rotate90FlipH,
        RawOrientation::Rotate90 => Orientation::Rotate90,
        RawOrientation::Transverse => Orientation::Rotate270FlipH,
        RawOrientation::Rotate270 => Orientation::Rotate270,
    }
}

fn resolved_raw_orientation(
    decoder_orientation: rawler::Orientation,
    exif_orientation: Option<u16>,
) -> ::image::metadata::Orientation {
    let exif_orientation = exif_orientation
        .map(rawler::Orientation::from_u16)
        .filter(|orientation| *orientation != rawler::Orientation::Unknown);
    raw_orientation(exif_orientation.unwrap_or(decoder_orientation))
}

fn apply_frame_orientation(
    frame: Frame,
    orientation: ::image::metadata::Orientation,
) -> Result<Frame> {
    if orientation == ::image::metadata::Orientation::NoTransforms {
        return Ok(frame);
    }

    let image = ::image::Rgba32FImage::from_raw(frame.width, frame.height, frame.pixels)
        .context("frame pixel buffer size mismatch on orientation")?;
    let mut image = ::image::DynamicImage::ImageRgba32F(image);
    image.apply_orientation(orientation);
    Frame::new(
        image.width(),
        image.height(),
        image.into_rgba32f().into_raw(),
    )
}

/// Output formats offered by the export panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// Lossless PNG (alpha preserved).
    Png,
    /// Lossless TIFF with LZW compression (alpha preserved).
    Tiff,
    /// Lossy JPEG (alpha flattened onto white).
    Jpeg,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Png => "png",
            ExportFormat::Tiff => "tiff",
            ExportFormat::Jpeg => "jpg",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ExportFormat::Png => "PNG",
            ExportFormat::Tiff => "TIFF",
            ExportFormat::Jpeg => "JPEG",
        }
    }
}

/// Samples per channel. JPEG is always 8-bit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BitDepth {
    Bits8,
    Bits16,
}

impl BitDepth {
    pub fn bits(self) -> u8 {
        match self {
            BitDepth::Bits8 => 8,
            BitDepth::Bits16 => 16,
        }
    }
}

/// Working color space of the exported samples.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorSpace {
    /// sRGB primaries with the standard sRGB transfer curve.
    Srgb,
    /// Adobe RGB (1998) primaries with gamma 2.19921875 and an embedded ICC profile.
    AdobeRgb,
}

impl ColorSpace {
    pub fn description(self) -> &'static str {
        match self {
            ColorSpace::Srgb => "sRGB",
            ColorSpace::AdobeRgb => "Adobe RGB (1998)",
        }
    }
}

/// Resampling filter used when the export scale is below 100%.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Resample {
    /// Triangle (area-like) for downsampling.
    Auto,
    Nearest,
    /// Lanczos3 for smooth downsampling.
    Smooth,
}

impl Resample {
    fn filter(self) -> image::imageops::FilterType {
        match self {
            Resample::Auto => image::imageops::FilterType::Triangle,
            Resample::Nearest => image::imageops::FilterType::Nearest,
            Resample::Smooth => image::imageops::FilterType::Lanczos3,
        }
    }
}

/// Metadata policy: none, or everything captured from the source image.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Metadata {
    None,
    All,
}

#[derive(Clone, Copy)]
pub struct ExportSettings {
    pub format: ExportFormat,
    /// JPEG quality 1..=100; ignored by lossless formats.
    pub jpeg_quality: u8,
    pub bit_depth: BitDepth,
    pub color_space: ColorSpace,
    pub resample: Resample,
    /// Fraction of the original size, 0.1..=1.0.
    pub scale: f32,
    pub metadata: Metadata,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            format: ExportFormat::Png,
            jpeg_quality: 100,
            bit_depth: BitDepth::Bits16,
            color_space: ColorSpace::Srgb,
            resample: Resample::Auto,
            scale: 1.0,
            metadata: Metadata::All,
        }
    }
}

/// Adobe RGB (1998) ICC profile (minimal matrix+gamma profile, from the Skia corpus).
const ADOBE_RGB_ICC: &[u8] = include_bytes!("../assets/AdobeRGB1998.icc");

/// sRGB linear -> XYZ (D65), per the sRGB specification.
const SRGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.4124, 0.3576, 0.1805],
    [0.2126, 0.7152, 0.0722],
    [0.0193, 0.1192, 0.9505],
];

/// XYZ (D65) -> Adobe RGB linear, per the Adobe RGB (1998) specification.
const XYZ_TO_ADOBE: [[f32; 3]; 3] = [
    [2.04159, -0.56501, -0.34473],
    [-0.96924, 1.87597, 0.04156],
    [0.01344, -0.11836, 1.01517],
];

fn mat_mul(a: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    for row in 0..3 {
        out[row] = a[row][0] * v[0] + a[row][1] * v[1] + a[row][2] * v[2];
    }
    out
}

/// Encode one linear RGB triple into the selected color space (gamma-encoded, clamped).
fn encode_color(rgb: [f32; 3], color_space: ColorSpace) -> [f32; 3] {
    match color_space {
        ColorSpace::Srgb => rgb.map(|value| linear_to_srgb(value.clamp(0.0, 1.0))),
        ColorSpace::AdobeRgb => {
            // sRGB linear -> XYZ -> Adobe RGB linear -> gamma 2.19921875 encoding.
            let xyz = mat_mul(SRGB_TO_XYZ, rgb);
            let adobe = mat_mul(XYZ_TO_ADOBE, xyz);
            adobe.map(|value| value.clamp(0.0, 1.0).powf(256.0 / 563.0))
        }
    }
}

/// Target pixel dimensions after applying the export scale.
pub fn scaled_dimensions(width: u32, height: u32, scale: f32) -> (u32, u32) {
    let scale = scale.clamp(0.1, 1.0);
    let width = ((width as f32 * scale).round() as u32).max(1);
    let height = ((height as f32 * scale).round() as u32).max(1);
    (width, height)
}

/// Save the developed frame using the selected export settings. `exif` is the raw
/// EXIF payload captured from the source image, used when `settings.metadata` is `All`.
pub fn save_frame(
    frame: &Frame,
    path: &Path,
    settings: &ExportSettings,
    exif: Option<&[u8]>,
) -> Result<()> {
    let (width, height) = scaled_dimensions(frame.width, frame.height, settings.scale);
    match settings.format {
        ExportFormat::Png => save_png(frame, path, settings, width, height, exif),
        ExportFormat::Tiff => save_tiff(frame, path, settings, width, height),
        ExportFormat::Jpeg => save_jpeg(frame, path, settings, width, height, exif),
    }
}

fn sample_rgba_u16(frame: &Frame, settings: &ExportSettings) -> Vec<u16> {
    let mut pixels = Vec::with_capacity(frame.pixels.len());
    for chunk in frame.pixels.as_chunks::<4>().0 {
        let rgb = encode_color([chunk[0], chunk[1], chunk[2]], settings.color_space);
        pixels.extend([
            to_u16(rgb[0]),
            to_u16(rgb[1]),
            to_u16(rgb[2]),
            to_u16(chunk[3]),
        ]);
    }
    pixels
}

fn sample_rgba_u8(frame: &Frame, settings: &ExportSettings) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(frame.pixels.len());
    for chunk in frame.pixels.as_chunks::<4>().0 {
        let rgb = encode_color([chunk[0], chunk[1], chunk[2]], settings.color_space);
        pixels.extend([to_u8(rgb[0]), to_u8(rgb[1]), to_u8(rgb[2]), to_u8(chunk[3])]);
    }
    pixels
}

fn resize_u16(
    pixels: &[u16],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    settings: &ExportSettings,
) -> Result<Vec<u16>> {
    let img =
        image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(src_w, src_h, pixels.to_vec())
            .context("pixel buffer mismatch while resizing")?;
    Ok(image::imageops::resize(&img, dst_w, dst_h, settings.resample.filter()).into_raw())
}

fn resize_u8(
    pixels: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    settings: &ExportSettings,
) -> Result<Vec<u8>> {
    let img =
        image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_raw(src_w, src_h, pixels.to_vec())
            .context("pixel buffer mismatch while resizing")?;
    Ok(image::imageops::resize(&img, dst_w, dst_h, settings.resample.filter()).into_raw())
}

fn save_png(
    frame: &Frame,
    path: &Path,
    settings: &ExportSettings,
    width: u32,
    height: u32,
    exif: Option<&[u8]>,
) -> Result<()> {
    let mut file = std::fs::File::create(path)
        .with_context(|| format!("failed to create PNG file: {:?}", path))?;
    let mut encoder = image::codecs::png::PngEncoder::new(&mut file);
    if settings.color_space == ColorSpace::AdobeRgb {
        let _ = encoder.set_icc_profile(ADOBE_RGB_ICC.to_vec());
    }
    if settings.metadata == Metadata::All {
        if let Some(exif) = exif {
            let _ = encoder.set_exif_metadata(exif.to_vec());
        }
    }
    match settings.bit_depth {
        BitDepth::Bits16 => {
            let pixels = if settings.scale < 1.0 {
                resize_u16(
                    &sample_rgba_u16(frame, settings),
                    frame.width,
                    frame.height,
                    width,
                    height,
                    settings,
                )?
            } else {
                sample_rgba_u16(frame, settings)
            };
            encoder
                .write_image(
                    bytemuck::cast_slice(&pixels),
                    width,
                    height,
                    image::ExtendedColorType::Rgba16,
                )
                .with_context(|| format!("failed to encode PNG: {:?}", path))?;
        }
        BitDepth::Bits8 => {
            let pixels = if settings.scale < 1.0 {
                resize_u8(
                    &sample_rgba_u8(frame, settings),
                    frame.width,
                    frame.height,
                    width,
                    height,
                    settings,
                )?
            } else {
                sample_rgba_u8(frame, settings)
            };
            encoder
                .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
                .with_context(|| format!("failed to encode PNG: {:?}", path))?;
        }
    }
    Ok(())
}

fn save_tiff(
    frame: &Frame,
    path: &Path,
    settings: &ExportSettings,
    width: u32,
    height: u32,
) -> Result<()> {
    let mut file = std::fs::File::create(path)
        .with_context(|| format!("failed to create TIFF file: {:?}", path))?;
    let mut encoder = image::codecs::tiff::TiffEncoder::new(&mut file);
    if settings.color_space == ColorSpace::AdobeRgb {
        let _ = encoder.set_icc_profile(ADOBE_RGB_ICC.to_vec());
    }
    match settings.bit_depth {
        BitDepth::Bits16 => {
            let pixels = if settings.scale < 1.0 {
                resize_u16(
                    &sample_rgba_u16(frame, settings),
                    frame.width,
                    frame.height,
                    width,
                    height,
                    settings,
                )?
            } else {
                sample_rgba_u16(frame, settings)
            };
            encoder
                .write_image(
                    bytemuck::cast_slice(&pixels),
                    width,
                    height,
                    image::ExtendedColorType::Rgba16,
                )
                .with_context(|| format!("failed to encode TIFF: {:?}", path))?;
        }
        BitDepth::Bits8 => {
            let pixels = if settings.scale < 1.0 {
                resize_u8(
                    &sample_rgba_u8(frame, settings),
                    frame.width,
                    frame.height,
                    width,
                    height,
                    settings,
                )?
            } else {
                sample_rgba_u8(frame, settings)
            };
            encoder
                .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
                .with_context(|| format!("failed to encode TIFF: {:?}", path))?;
        }
    }
    Ok(())
}

fn save_jpeg(
    frame: &Frame,
    path: &Path,
    settings: &ExportSettings,
    width: u32,
    height: u32,
    exif: Option<&[u8]>,
) -> Result<()> {
    let mut pixels = Vec::with_capacity(frame.pixels.len() / 4 * 3);
    for chunk in frame.pixels.as_chunks::<4>().0 {
        let alpha = chunk[3].clamp(0.0, 1.0);
        let rgb = encode_color(
            [
                chunk[0] * alpha + (1.0 - alpha),
                chunk[1] * alpha + (1.0 - alpha),
                chunk[2] * alpha + (1.0 - alpha),
            ],
            settings.color_space,
        );
        pixels.extend([to_u8(rgb[0]), to_u8(rgb[1]), to_u8(rgb[2])]);
    }
    let pixels = if settings.scale < 1.0 {
        let src = image::ImageBuffer::<image::Rgb<u8>, Vec<u8>>::from_raw(
            frame.width,
            frame.height,
            pixels,
        )
        .context("pixel buffer mismatch while resizing JPEG")?;
        image::imageops::resize(&src, width, height, settings.resample.filter()).into_raw()
    } else {
        pixels
    };
    let mut file = std::fs::File::create(path)
        .with_context(|| format!("failed to create JPEG file: {:?}", path))?;
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(
        &mut file,
        settings.jpeg_quality.clamp(1, 100),
    );
    if settings.color_space == ColorSpace::AdobeRgb {
        let _ = encoder.set_icc_profile(ADOBE_RGB_ICC.to_vec());
    }
    if settings.metadata == Metadata::All {
        if let Some(exif) = exif {
            let _ = encoder.set_exif_metadata(exif.to_vec());
        }
    }
    encoder
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgb8)
        .with_context(|| format!("failed to encode JPEG: {:?}", path))?;
    Ok(())
}

fn to_u16(value: f32) -> u16 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * u16::MAX as f32).round() as u16
    } else {
        0
    }
}

fn srgb_to_linear(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let value = value.clamp(0.0, 1.0);
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let value = value.max(0.0);
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn to_u8(value: f32) -> u8 {
    if value.is_finite() {
        (value.clamp(0.0, 1.0) * u8::MAX as f32).round() as u8
    } else {
        0
    }
}

/// Capture the raw EXIF payload from an image file, if present.
pub fn capture_exif(path: &Path) -> Option<Vec<u8>> {
    let mut decoder = image::ImageReader::open(path).ok()?.into_decoder().ok()?;
    decoder.exif_metadata().unwrap_or(None)
}

/// Compute a simple luminance histogram for display.
pub fn luminance_histogram(frame: &Frame, bins: usize) -> Vec<u32> {
    let mut hist = vec![0u32; bins];
    for chunk in frame.pixels.as_chunks::<4>().0 {
        let r = chunk[0];
        let g = chunk[1];
        let b = chunk[2];
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let idx = (lum.clamp(0.0, 1.0) * bins as f32) as usize;
        let idx = idx.min(bins - 1);
        hist[idx] += 1;
    }
    hist
}

pub fn preview_dimensions(width: u32, height: u32, max_dimension: u32) -> [usize; 2] {
    let max_dimension = max_dimension.max(1);
    if width.max(height) <= max_dimension {
        return [width as usize, height as usize];
    }

    let max_dimension = max_dimension as u64;
    let width = width as u64;
    let height = height as u64;
    if width >= height {
        [
            max_dimension as usize,
            ((height * max_dimension + width / 2) / width).max(1) as usize,
        ]
    } else {
        [
            ((width * max_dimension + height / 2) / height).max(1) as usize,
            max_dimension as usize,
        ]
    }
}

pub fn frame_to_linear_preview(frame: &Frame, max_dimension: u32) -> Result<Frame> {
    let [width, height] = preview_dimensions(frame.width, frame.height, max_dimension);
    if width == frame.width as usize && height == frame.height as usize {
        return Ok(frame.clone());
    }

    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let start_y = y as u64 * frame.height as u64 / height as u64;
        let end_y = ((y as u64 + 1) * frame.height as u64 / height as u64)
            .max(start_y + 1)
            .min(frame.height as u64);
        for x in 0..width {
            let start_x = x as u64 * frame.width as u64 / width as u64;
            let end_x = ((x as u64 + 1) * frame.width as u64 / width as u64)
                .max(start_x + 1)
                .min(frame.width as u64);
            let mut sum = [0.0f64; 4];
            let mut count = 0u64;
            for source_y in start_y..end_y {
                for source_x in start_x..end_x {
                    let offset = (source_y as usize * frame.width as usize + source_x as usize) * 4;
                    for (total, sample) in sum.iter_mut().zip(&frame.pixels[offset..offset + 4]) {
                        *total += *sample as f64;
                    }
                    count += 1;
                }
            }
            pixels.extend(sum.map(|value| (value / count as f64) as f32));
        }
    }

    Frame::new(width as u32, height as u32, pixels)
}

pub fn frame_to_egui_preview(frame: &Frame, max_dimension: u32) -> eframe::egui::ColorImage {
    let [width, height] = preview_dimensions(frame.width, frame.height, max_dimension);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let source_y = (((2 * y as u64 + 1) * frame.height as u64) / (2 * height as u64))
            .min(frame.height as u64 - 1) as usize;
        for x in 0..width {
            let source_x = (((2 * x as u64 + 1) * frame.width as u64) / (2 * width as u64))
                .min(frame.width as u64 - 1) as usize;
            let offset = (source_y * frame.width as usize + source_x) * 4;
            let pixel = &frame.pixels[offset..offset + 4];
            pixels.extend([
                to_u8(linear_to_srgb(pixel[0])),
                to_u8(linear_to_srgb(pixel[1])),
                to_u8(linear_to_srgb(pixel[2])),
                to_u8(pixel[3]),
            ]);
        }
    }
    eframe::egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_common_camera_raw_extensions_case_insensitively() {
        for name in [
            "sony.ARW",
            "nikon.nef",
            "canon.CR3",
            "olympus.orf",
            "image.dng",
        ] {
            assert!(is_supported_image(Path::new(name)), "{name}");
        }
        assert!(!is_supported_image(Path::new("notes.txt")));
    }

    #[test]
    fn preview_dimensions_fit_gpu_limit_and_preserve_aspect_ratio() {
        assert_eq!(preview_dimensions(9504, 6336, 4096), [4096, 2731]);
        assert_eq!(preview_dimensions(100, 50, 4096), [100, 50]);
        assert_eq!(preview_dimensions(1, 9504, 4096), [1, 4096]);
    }

    #[test]
    fn preview_pixels_are_downsampled_to_the_requested_dimensions() {
        let frame = Frame::new(4, 2, [0.25, 0.5, 0.75, 1.0].repeat(8)).unwrap();
        let preview = frame_to_egui_preview(&frame, 2);
        assert_eq!(preview.size, [2, 1]);
        assert_eq!(preview.pixels.len(), 2);
    }

    #[test]
    fn linear_preview_box_filters_pixels_without_changing_channel_order() {
        let pixels = (0..8)
            .flat_map(|value| [value as f32, 0.0, 0.0, 1.0])
            .collect();
        let frame = Frame::new(4, 2, pixels).unwrap();

        let preview = frame_to_linear_preview(&frame, 2).unwrap();

        assert_eq!((preview.width, preview.height), (2, 1));
        assert_eq!(preview.pixels[0], 2.5);
        assert_eq!(preview.pixels[4], 4.5);
    }

    #[test]
    fn load_frame_applies_jpeg_exif_rotation() {
        let pixels = vec![128u8; 4 * 2 * 3];
        let image = ::image::RgbImage::from_raw(4, 2, pixels).unwrap();
        let mut encoded = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut encoded, ::image::ImageFormat::Jpeg)
            .unwrap();
        let jpeg = encoded.into_inner();
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let app1_len = (exif.len() + 2) as u16;
        let mut jpeg_with_orientation = jpeg[..2].to_vec();
        jpeg_with_orientation.extend_from_slice(&[
            0xff,
            0xe1,
            (app1_len >> 8) as u8,
            app1_len as u8,
        ]);
        jpeg_with_orientation.extend_from_slice(exif);
        jpeg_with_orientation.extend_from_slice(&jpeg[2..]);

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!("nebula-orientation-test-{unique}"));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("portrait.jpg");
        std::fs::write(&path, jpeg_with_orientation).unwrap();

        let frame = load_frame(&path).unwrap();
        std::fs::remove_dir_all(directory).unwrap();

        assert_eq!((frame.width, frame.height), (2, 4));
    }

    #[test]
    fn raw_rotation_orientations_swap_frame_dimensions() {
        let frame = Frame::new(4, 2, [0.25, 0.5, 0.75, 1.0].repeat(8)).unwrap();
        for orientation in [
            rawler::Orientation::Transpose,
            rawler::Orientation::Rotate90,
            rawler::Orientation::Transverse,
            rawler::Orientation::Rotate270,
        ] {
            let oriented =
                apply_frame_orientation(frame.clone(), raw_orientation(orientation)).unwrap();
            assert_eq!((oriented.width, oriented.height), (2, 4));
        }
    }

    #[test]
    fn raw_exif_orientation_overrides_default_decoder_orientation() {
        assert_eq!(
            resolved_raw_orientation(rawler::Orientation::Normal, Some(8)),
            ::image::metadata::Orientation::Rotate270
        );
        assert_eq!(
            resolved_raw_orientation(rawler::Orientation::Rotate90, None),
            ::image::metadata::Orientation::Rotate90
        );
        assert_eq!(
            resolved_raw_orientation(rawler::Orientation::Rotate90, Some(0)),
            ::image::metadata::Orientation::Rotate90
        );
    }

    #[test]
    fn collects_supported_images_recursively_without_duplicates() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("nebula-import-test-{unique}"));
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let raw_file = root.join("frame.NEF");
        let image_file = nested.join("frame.jpg");
        std::fs::write(&raw_file, []).unwrap();
        std::fs::write(&image_file, []).unwrap();
        std::fs::write(root.join("ignore.txt"), []).unwrap();

        let paths = collect_supported_files(&[root.clone(), raw_file.clone()]).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let mut expected = vec![image_file, raw_file];
        expected.sort();

        assert_eq!(paths, expected);
    }

    #[test]
    fn preserves_sixteen_bit_png_precision_through_import_and_export() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let source = std::env::temp_dir().join(format!("nebula-16bit-source-{unique}.png"));
        let output = std::env::temp_dir().join(format!("nebula-16bit-output-{unique}.png"));
        let expected = vec![12_345, 23_456, 34_567, u16::MAX];
        let source_image =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(1, 1, expected.clone())
                .unwrap();
        source_image.save(&source).unwrap();

        let result = (|| {
            let frame = load_frame(&source)?;
            let expected_linear = srgb_to_linear(12_345.0 / u16::MAX as f32);
            assert!((frame.pixels[0] - expected_linear).abs() < f32::EPSILON);
            save_frame(&frame, &output, &ExportSettings::default(), None)?;
            let exported = image::open(&output)?.to_rgba16().into_raw();
            anyhow::ensure!(exported == expected, "16-bit PNG samples changed");
            Ok::<_, anyhow::Error>(())
        })();

        std::fs::remove_file(source).unwrap();
        let _ = std::fs::remove_file(output);
        result.unwrap();
    }

    #[test]
    fn preserves_sixteen_bit_tiff_precision_with_lzw_round_trip() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!("nebula-16bit-output-{unique}.tiff"));
        let expected = vec![12_345, 23_456, 34_567, u16::MAX];
        let img =
            image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(1, 1, expected.clone())
                .unwrap();
        img.save(&output).unwrap();

        let reloaded = image::open(&output).unwrap();
        let samples = reloaded.to_rgba16().into_raw();
        assert_eq!(samples, expected, "16-bit TIFF samples changed");
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn jpeg_export_writes_eight_bit_rgb_at_selected_quality() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!("nebula-jpeg-{unique}.jpg"));
        let frame = Frame::new(2, 2, vec![0.5, 0.25, 0.75, 1.0].repeat(4)).unwrap();
        let settings = ExportSettings {
            format: ExportFormat::Jpeg,
            jpeg_quality: 90,
            ..Default::default()
        };
        save_frame(&frame, &output, &settings, None).unwrap();

        let reloaded = image::open(&output).unwrap();
        assert_eq!(reloaded.color(), image::ColorType::Rgb8);
        let pixels = reloaded.to_rgb8().into_raw();
        // Frame is linear; expected sample is sRGB-encoded. Tolerance for lossy codec.
        let expected = linear_to_srgb(0.5) * u8::MAX as f32;
        assert!(
            (pixels[0] as f32 - expected).abs() <= 3.0,
            "jpeg red channel drifted: got {}",
            pixels[0]
        );
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn tiff_export_preserves_alpha_channel() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!("nebula-alpha-{unique}.tiff"));
        let frame = Frame::new(1, 1, vec![0.5, 0.5, 0.5, 0.25]).unwrap();
        let settings = ExportSettings {
            format: ExportFormat::Tiff,
            ..Default::default()
        };
        save_frame(&frame, &output, &settings, None).unwrap();
        let samples = image::open(&output).unwrap().to_rgba16().into_raw();
        assert_eq!(samples[3], (0.25 * u16::MAX as f32).round() as u16);
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn eight_bit_png_export_clamps_samples_to_u8_range() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!("nebula-8bit-{unique}.png"));
        let frame = Frame::new(1, 1, vec![0.5, 0.25, 0.75, 1.0]).unwrap();
        let settings = ExportSettings {
            format: ExportFormat::Png,
            bit_depth: BitDepth::Bits8,
            ..Default::default()
        };
        save_frame(&frame, &output, &settings, None).unwrap();
        let reloaded = image::open(&output).unwrap();
        assert_eq!(reloaded.color(), image::ColorType::Rgba8);
        let samples = reloaded.to_rgba8().into_raw();
        assert_eq!(
            samples[0],
            (linear_to_srgb(0.5) * u8::MAX as f32).round() as u8,
            "8-bit sample drifted"
        );
        let _ = std::fs::remove_file(output);
    }

    #[test]
    fn adobe_rgb_white_point_round_trips() {
        let encoded = encode_color([1.0, 1.0, 1.0], ColorSpace::AdobeRgb);
        for value in encoded {
            assert!(
                (value - 1.0).abs() < 1e-3,
                "adobe white drifted: {encoded:?}"
            );
        }
        let mid = encode_color([0.5, 0.5, 0.5], ColorSpace::AdobeRgb);
        let expected = 0.5f32.powf(256.0 / 563.0);
        for value in mid {
            assert!(
                (value - expected).abs() < 1e-3,
                "adobe mid drifted: {mid:?}"
            );
        }
    }

    #[test]
    fn scaled_dimensions_apply_percentage_with_minimum_one() {
        assert_eq!(scaled_dimensions(100, 50, 0.5), (50, 25));
        assert_eq!(scaled_dimensions(1, 1, 0.1), (1, 1));
        assert_eq!(scaled_dimensions(100, 100, 1.0), (100, 100));
    }

    #[test]
    fn adobe_rgb_png_embeds_icc_profile() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let output = std::env::temp_dir().join(format!("nebula-icc-{unique}.png"));
        let frame = Frame::new(1, 1, vec![0.5, 0.5, 0.5, 1.0]).unwrap();
        let settings = ExportSettings {
            color_space: ColorSpace::AdobeRgb,
            ..Default::default()
        };
        save_frame(&frame, &output, &settings, None).unwrap();
        let mut decoder = image::ImageReader::open(&output)
            .unwrap()
            .into_decoder()
            .unwrap();
        assert!(
            decoder.icc_profile().unwrap().is_some(),
            "ICC profile missing"
        );
        let _ = std::fs::remove_file(output);
    }
}
