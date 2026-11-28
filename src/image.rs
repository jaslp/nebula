//! Image loading and saving (RGBA8).

use anyhow::{Context, Result};

use crate::gpu::Frame;

/// Load an image file as an RGBA8 frame.
pub fn load_frame(path: &std::path::Path) -> Result<Frame> {
    let img = image::open(path).with_context(|| format!("failed to open image: {:?}", path))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let pixels = rgba.into_raw();
    Frame::new(w, h, pixels).with_context(|| format!("invalid frame from {:?}", path))
}

/// Save an RGBA8 frame as PNG.
pub fn save_frame_png(frame: &Frame, path: &std::path::Path) -> Result<()> {
    let img = image::RgbaImage::from_raw(frame.width, frame.height, frame.pixels.clone())
        .context("frame pixel buffer size mismatch on save")?;
    img.save(path).with_context(|| format!("failed to save PNG: {:?}", path))
}

/// Compute a simple luminance histogram for display.
pub fn luminance_histogram(frame: &Frame, bins: usize) -> Vec<u32> {
    let mut hist = vec![0u32; bins];
    for chunk in frame.pixels.chunks_exact(4) {
        let r = chunk[0] as f32;
        let g = chunk[1] as f32;
        let b = chunk[2] as f32;
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let idx = ((lum / 255.0) * bins as f32) as usize;
        let idx = idx.min(bins - 1);
        hist[idx] += 1;
    }
    hist
}

/// Convert a frame to an egui ColorImage (unmultiplied RGBA8).
pub fn frame_to_egui(frame: &Frame) -> eframe::egui::ColorImage {
    eframe::egui::ColorImage::from_rgba_unmultiplied(
        [frame.width as usize, frame.height as usize],
        &frame.pixels,
    )
}

