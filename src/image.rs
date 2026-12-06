//! Image loading and saving with floating-point RGBA processing.

use ::image::ImageDecoder as _;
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

/// Save a developed frame as a 16-bit-per-channel PNG.
pub fn save_frame_png(frame: &Frame, path: &std::path::Path) -> Result<()> {
    let mut pixels = Vec::with_capacity(frame.pixels.len());
    for pixel in frame.pixels.as_chunks::<4>().0 {
        pixels.extend([
            to_u16(linear_to_srgb(pixel[0])),
            to_u16(linear_to_srgb(pixel[1])),
            to_u16(linear_to_srgb(pixel[2])),
            to_u16(pixel[3]),
        ]);
    }
    let img = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(
        frame.width,
        frame.height,
        pixels,
    )
    .context("frame pixel buffer size mismatch on save")?;
    img.save(path)
        .with_context(|| format!("failed to save PNG: {:?}", path))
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
            save_frame_png(&frame, &output)?;
            let exported = image::open(&output)?.to_rgba16().into_raw();
            anyhow::ensure!(exported == expected, "16-bit PNG samples changed");
            Ok::<_, anyhow::Error>(())
        })();

        std::fs::remove_file(source).unwrap();
        let _ = std::fs::remove_file(output);
        result.unwrap();
    }
}
