use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::path::Path;

use crate::gpu::Frame;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MaskKind {
    #[default]
    Sky,
    Horizon,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrushTool {
    #[default]
    Add,
    Erase,
    Autofill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushSettings {
    pub add_radius: u32,
    pub erase_radius: u32,
    pub autofill_radius: u32,
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self {
            add_radius: 24,
            erase_radius: 24,
            autofill_radius: 96,
        }
    }
}

impl BrushSettings {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let contents = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read mask settings: {path:?}"))?;
        let mut settings = Self::default();
        let mut seen_add = false;
        let mut seen_erase = false;
        let mut seen_fill = false;
        for line in contents.lines().filter(|line| !line.trim().is_empty()) {
            let (key, value) = line
                .split_once('=')
                .with_context(|| format!("invalid mask setting: {line:?}"))?;
            let radius = value
                .trim()
                .parse::<u32>()
                .with_context(|| format!("invalid radius for {key:?}"))?;
            anyhow::ensure!((1..=2048).contains(&radius), "mask radius out of range");
            match key.trim() {
                "add_radius" if !seen_add => {
                    settings.add_radius = radius;
                    seen_add = true;
                }
                "erase_radius" if !seen_erase => {
                    settings.erase_radius = radius;
                    seen_erase = true;
                }
                "autofill_radius" if !seen_fill => {
                    settings.autofill_radius = radius;
                    seen_fill = true;
                }
                key => anyhow::bail!("unknown or duplicate mask setting: {key:?}"),
            }
        }
        Ok(settings)
    }

    pub fn save(self, path: &Path) -> Result<()> {
        let parent = path.parent().context("mask settings path has no parent")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create settings folder: {parent:?}"))?;
        let contents = format!(
            "add_radius={}\nerase_radius={}\nautofill_radius={}\n",
            self.add_radius, self.erase_radius, self.autofill_radius
        );
        std::fs::write(path, contents)
            .with_context(|| format!("failed to save mask settings: {path:?}"))
    }
}

#[derive(Clone, Debug)]
pub struct MaskLayer {
    pub pixels: Vec<u8>,
    base_pixels: Vec<u8>,
    pub color: [u8; 3],
    pub opacity: f32,
    pub visible: bool,
    pub width: u32,
    pub height: u32,
}

impl MaskLayer {
    pub fn new(color: [u8; 3]) -> Self {
        Self {
            pixels: Vec::new(),
            base_pixels: Vec::new(),
            color,
            opacity: 0.45,
            visible: true,
            width: 0,
            height: 0,
        }
    }

    pub fn ensure_dimensions(&mut self, width: u32, height: u32) -> Result<()> {
        let count = (width as usize)
            .checked_mul(height as usize)
            .context("mask dimensions overflow")?;
        anyhow::ensure!(count > 0, "mask dimensions must be non-zero");
        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.pixels = vec![0; count];
            self.base_pixels = vec![0; count];
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
        self.base_pixels.fill(0);
    }

    /// Restaura una máscara guardada en un proyecto (píxeles y píxeles base).
    pub fn restore(
        &mut self,
        width: u32,
        height: u32,
        color: [u8; 3],
        opacity: f32,
        visible: bool,
        pixels: Vec<u8>,
    ) {
        self.width = width;
        self.height = height;
        self.color = color;
        self.opacity = opacity;
        self.visible = visible;
        self.pixels = pixels.clone();
        self.base_pixels = pixels;
    }

    pub fn replace_selection(&mut self, pixels: &[u8]) -> Result<()> {
        anyhow::ensure!(
            pixels.len() == self.pixels.len(),
            "replacement mask size mismatch"
        );
        self.pixels.copy_from_slice(pixels);
        self.base_pixels.copy_from_slice(pixels);
        Ok(())
    }

    pub fn paint_stroke(&mut self, from: (u32, u32), to: (u32, u32), radius: u32, value: u8) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let dx = to.0 as f32 - from.0 as f32;
        let dy = to.1 as f32 - from.1 as f32;
        let spacing = radius.max(1) as f32;
        let steps = (dx.abs().max(dy.abs()) / spacing).ceil().max(1.0) as u32;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let x = (from.0 as f32 + dx * t).round() as u32;
            let y = (from.1 as f32 + dy * t).round() as u32;
            paint_disk(
                &mut self.base_pixels,
                self.width,
                self.height,
                x,
                y,
                radius,
                value,
            );
            paint_disk(
                &mut self.pixels,
                self.width,
                self.height,
                x,
                y,
                radius,
                value,
            );
        }
    }

    pub fn autofill(
        &mut self,
        frame: &Frame,
        seed: (u32, u32),
        radius: u32,
        edge_threshold: f32,
    ) -> Result<()> {
        anyhow::ensure!(
            frame.width == self.width && frame.height == self.height,
            "autofill frame dimensions mismatch"
        );
        anyhow::ensure!(
            edge_threshold.is_finite() && edge_threshold > 0.0,
            "autofill edge threshold must be positive"
        );
        let width = self.width as usize;
        anyhow::ensure!(
            seed.0 < self.width && seed.1 < self.height,
            "autofill seed is outside the image"
        );
        let radius = radius.max(1);
        let radius_sq = (radius as i64) * (radius as i64);
        let min_x = seed.0.saturating_sub(radius);
        let max_x = seed.0.saturating_add(radius).min(self.width - 1);
        let min_y = seed.1.saturating_sub(radius);
        let max_y = seed.1.saturating_add(radius).min(self.height - 1);
        let region_width = (max_x - min_x + 1) as usize;
        let region_height = (max_y - min_y + 1) as usize;
        let region_len = region_width
            .checked_mul(region_height)
            .context("autofill region dimensions overflow")?;
        let seed_local_x = (seed.0 - min_x) as usize;
        let seed_local_y = (seed.1 - min_y) as usize;
        let seed_local_index = seed_local_y * region_width + seed_local_x;
        let seed_index = seed.1 as usize * width + seed.0 as usize;
        let seed_color = rgb(frame, seed_index);
        let seed_lum = luminance_from_rgb(seed_color);
        let max_color_distance_sq = edge_threshold * edge_threshold * 3.0;
        let mut visited = vec![false; region_len];
        let mut queue = VecDeque::from([seed_local_index]);
        visited[seed_local_index] = true;

        while let Some(local_index) = queue.pop_front() {
            let local_x = local_index % region_width;
            let local_y = local_index / region_width;
            let x = min_x as usize + local_x;
            let y = min_y as usize + local_y;
            let index = y * width + x;
            self.base_pixels[index] = u8::MAX;
            self.pixels[index] = u8::MAX;
            let neighbors = [
                (local_x.checked_sub(1), Some(local_y)),
                (
                    (local_x + 1 < region_width).then_some(local_x + 1),
                    Some(local_y),
                ),
                (Some(local_x), local_y.checked_sub(1)),
                (
                    Some(local_x),
                    (local_y + 1 < region_height).then_some(local_y + 1),
                ),
            ];
            for (neighbor_x, neighbor_y) in neighbors {
                let (Some(neighbor_x), Some(neighbor_y)) = (neighbor_x, neighbor_y) else {
                    continue;
                };
                let global_x = min_x as usize + neighbor_x;
                let global_y = min_y as usize + neighbor_y;
                let distance_x = global_x as i64 - seed.0 as i64;
                let distance_y = global_y as i64 - seed.1 as i64;
                if distance_x * distance_x + distance_y * distance_y > radius_sq {
                    continue;
                }
                let neighbor = global_y * width + global_x;
                let neighbor_local = neighbor_y * region_width + neighbor_x;
                if visited[neighbor_local] {
                    continue;
                }
                visited[neighbor_local] = true;
                let neighbor_color = rgb(frame, neighbor);
                let luminance_delta = (luminance_from_rgb(neighbor_color) - seed_lum).abs();
                if luminance_delta <= edge_threshold
                    && color_distance_squared(seed_color, neighbor_color) <= max_color_distance_sq
                {
                    queue.push_back(neighbor_local);
                }
            }
        }
        Ok(())
    }

    pub fn refine(&mut self, frame: &Frame, sensitivity: f32) -> Result<()> {
        anyhow::ensure!(
            frame.width == self.width && frame.height == self.height,
            "mask refinement frame dimensions mismatch"
        );
        anyhow::ensure!(
            sensitivity.is_finite() && (0.0..=1.0).contains(&sensitivity),
            "mask refinement sensitivity must be between zero and one"
        );
        if self.base_pixels.iter().all(|value| *value == 0) {
            self.pixels.fill(0);
            return Ok(());
        }
        self.pixels.copy_from_slice(&self.base_pixels);
        if sensitivity == 0.0 {
            return Ok(());
        }

        let width = self.width as usize;
        let height = self.height as usize;
        let contrast_threshold = 0.2 - sensitivity * 0.18;
        let contrast_threshold_sq = contrast_threshold * contrast_threshold;
        for index in 0..self.base_pixels.len() {
            let current = self.base_pixels[index];
            if current == 0 {
                continue;
            }
            let x = index % width;
            let y = index / width;
            let mut sum = 0.0f32;
            let mut count = 0.0f32;
            let mut edge = 0.0f32;
            let mut boundary = false;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                        continue;
                    }
                    let neighbor = ny as usize * width + nx as usize;
                    let neighbor_mask = self.base_pixels[neighbor];
                    sum += neighbor_mask as f32;
                    count += 1.0;
                    if neighbor_mask != current {
                        boundary = true;
                        edge = edge.max(color_distance_squared(
                            rgb(frame, index),
                            rgb(frame, neighbor),
                        ));
                    }
                }
            }
            if boundary {
                let edge_guard = (edge / contrast_threshold_sq).clamp(0.0, 1.0);
                let blend = sensitivity * (1.0 - edge_guard) * 0.5;
                let value = current as f32 * (1.0 - blend) + sum / count * blend;
                self.pixels[index] = value.round().clamp(0.0, u8::MAX as f32) as u8;
            }
        }
        Ok(())
    }
}

pub fn detect_sky_mask(preview: &Frame, width: u32, height: u32) -> Result<Vec<u8>> {
    anyhow::ensure!(
        preview.width >= 8 && preview.height >= 8,
        "sky detection preview is too small"
    );
    anyhow::ensure!(
        preview.width.max(preview.height) <= 1024,
        "sky detection preview exceeds its 1024-pixel limit"
    );
    anyhow::ensure!(
        width > 0 && height > 0,
        "sky detection target dimensions must be non-zero"
    );

    let region = flood_sky_region(preview)?;
    let target_width = width as usize;
    let target_height = height as usize;
    let pixel_count = target_width
        .checked_mul(target_height)
        .context("sky mask dimensions overflow")?;
    let scale_x = preview.width as f32 / width as f32;
    let scale_y = preview.height as f32 / height as f32;
    let mut mask = vec![0u8; pixel_count];
    for y in 0..target_height {
        let source_y =
            ((y as f32 + 0.5) * scale_y - 0.5).clamp(0.0, preview.height as f32 - 1.0) as usize;
        let row = &mut mask[y * target_width..(y + 1) * target_width];
        for (x, value) in row.iter_mut().enumerate() {
            let source_x =
                ((x as f32 + 0.5) * scale_x - 0.5).clamp(0.0, preview.width as f32 - 1.0) as usize;
            *value = region[source_y * preview.width as usize + source_x];
        }
    }
    feather_mask(&mut mask, target_width, target_height);
    Ok(mask)
}

/// Nearest-neighbor resample of a full-resolution mask to a target size, so the
/// sky mask matches a preview frame's resolution before LP/stacking.
pub fn downsample_mask(mask: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let dst_w = dst_w as usize;
    let dst_h = dst_h as usize;
    let mut out = vec![0u8; dst_w * dst_h];
    if src_w == 0
        || src_h == 0
        || dst_w == 0
        || dst_h == 0
        || mask.len() != src_w as usize * src_h as usize
    {
        return out;
    }
    for y in 0..dst_h {
        let sy = ((y as f32 + 0.5) * src_h as f32 / dst_h as f32 - 0.5)
            .clamp(0.0, src_h as f32 - 1.0) as usize;
        let src_row = sy * src_w as usize;
        let dst_row = y * dst_w;
        for x in 0..dst_w {
            let sx = ((x as f32 + 0.5) * src_w as f32 / dst_w as f32 - 0.5)
                .clamp(0.0, src_w as f32 - 1.0) as usize;
            out[dst_row + x] = mask[src_row + sx];
        }
    }
    out
}

/// Grow the sky as the region connected to the top edge whose color changes
/// gradually. Unlike a single skyline, this follows irregular boundaries:
/// buildings, trees and vegetation produce sharp local color jumps, so the
/// flood stops at them instead of averaging across the whole column.
fn flood_sky_region(frame: &Frame) -> Result<Vec<u8>> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let mut mask = vec![0u8; width * height];
    let mut queue = VecDeque::with_capacity(width);
    for x in 0..width {
        mask[x] = u8::MAX;
        queue.push_back(x);
    }
    // Luminance gate: the sky is the brighter region attached to the top edge.
    // Pixels much darker than the seed row (ground, shadowed obstacles) are
    // excluded, which stops the flood at gradual horizons a per-step threshold
    // cannot catch.
    let seed_lum: f32 = (0..width)
        .map(|x| luminance_from_rgb(rgb(frame, x)))
        .sum::<f32>()
        / width as f32;
    let lum_gate = seed_lum * 0.4;
    // Global sky reference: mean color of the seed row. Regions far from the
    // sky's average color (buildings, foliage) are excluded even when locally
    // continuous, which stops gradual leaks into architecture.
    let seed_mean: [f32; 3] = {
        let mut acc = [0.0f32; 3];
        for x in 0..width {
            let c = rgb(frame, x);
            for ch in 0..3 {
                acc[ch] += c[ch];
            }
        }
        for ch in 0..3 {
            acc[ch] /= width as f32;
        }
        acc
    };
    let ref_tol_sq = 0.12f32 * 0.12f32;
    // Max per-step color change allowed while growing. Sharp jumps (obstacle
    // edges) exceed this and stop the flood.
    let step_threshold_sq = 0.06f32 * 0.06f32;
    let mut sky_count = width;
    while let Some(index) = queue.pop_front() {
        let x = index % width;
        let y = index / width;
        let current = rgb(frame, index);
        let neighbors = [
            (x + 1, y),
            (x.wrapping_sub(1), y),
            (x, y + 1),
            (x, y.wrapping_sub(1)),
        ];
        for (nx, ny) in neighbors {
            if nx >= width || ny >= height {
                continue;
            }
            let neighbor_index = ny * width + nx;
            if mask[neighbor_index] != 0 {
                continue;
            }
            let neighbor = rgb(frame, neighbor_index);
            if luminance_from_rgb(neighbor) < lum_gate {
                continue;
            }
            if color_distance_squared(neighbor, seed_mean) >= ref_tol_sq {
                continue;
            }
            if color_distance_squared(neighbor, current) >= step_threshold_sq {
                continue;
            }
            mask[neighbor_index] = u8::MAX;
            sky_count += 1;
            queue.push_back(neighbor_index);
        }
    }
    let coverage = sky_count as f32 / (width * height) as f32;
    // Only reject when the flood never stopped (near-uniform image, no horizon).
    // A mostly-sky photo with a thin foreground legitimately covers 0.9-0.98.
    anyhow::ensure!(
        coverage <= 0.98,
        "no se detectó un horizonte con contraste suficiente"
    );
    Ok(mask)
}

/// Light blur that softens the binary sky boundary into a feathered edge.
fn feather_mask(mask: &mut [u8], width: usize, height: usize) {
    if width < 3 || height < 3 {
        return;
    }
    let mut source = mask.to_vec();
    let mut target = vec![0u8; mask.len()];
    for _ in 0..2 {
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let mut sum = 0u32;
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        sum += source[(y as i32 + dy) as usize * width + (x as i32 + dx) as usize]
                            as u32;
                    }
                }
                target[y * width + x] = (sum / 9) as u8;
            }
        }
        // Preserve the outer border (sky must stay solid at the top edge).
        for x in 0..width {
            target[x] = source[x];
            target[(height - 1) * width + x] = source[(height - 1) * width + x];
        }
        for y in 0..height {
            target[y * width] = source[y * width];
            target[y * width + width - 1] = source[y * width + width - 1];
        }
        std::mem::swap(&mut source, &mut target);
    }
    mask.copy_from_slice(&source);
}

/// Paint a disk with a scanline: for each row, derive the horizontal span
/// directly from the circle equation instead of scanning the full bounding
/// box. Cuts the per-disk work from the square `(2r+1)^2` to the actual disk
/// area (~`pi*r^2`), and replaces every per-pixel `dx^2+dy^2` comparison with
/// one `sqrt` per row.
fn paint_disk(
    pixels: &mut [u8],
    width: u32,
    height: u32,
    center_x: u32,
    center_y: u32,
    radius: u32,
    value: u8,
) {
    let radius = radius.max(1) as i64;
    let radius_sq = radius * radius;
    let min_x = (center_x as i64 - radius).max(0) as u32;
    let max_x = (center_x as i64 + radius).min(width as i64 - 1) as u32;
    let min_y = (center_y as i64 - radius).max(0) as u32;
    let max_y = (center_y as i64 + radius).min(height as i64 - 1) as u32;
    let row_stride = width as usize;
    for y in min_y..=max_y {
        let dy = y as i64 - center_y as i64;
        let dy_sq = dy * dy;
        let remaining = radius_sq - dy_sq;
        if remaining < 0 {
            continue;
        }
        // Horizontal half-extent: floor(sqrt(radius^2 - dy^2)).
        let x_span = (remaining as f64).sqrt() as i64;
        let x_min = (center_x as i64 - x_span).max(min_x as i64) as u32;
        let x_max = (center_x as i64 + x_span).min(max_x as i64) as u32;
        let row_base = y as usize * row_stride;
        for x in x_min..=x_max {
            pixels[row_base + x as usize] = value;
        }
    }
}

fn rgb(frame: &Frame, pixel_index: usize) -> [f32; 3] {
    let offset = pixel_index * 4;
    [
        frame.pixels[offset],
        frame.pixels[offset + 1],
        frame.pixels[offset + 2],
    ]
}

fn luminance_from_rgb(color: [f32; 3]) -> f32 {
    0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2]
}

fn color_distance_squared(left: [f32; 3], right: [f32; 3]) -> f32 {
    let red = left[0] - right[0];
    let green = left[1] - right[1];
    let blue = left[2] - right[2];
    red * red + green * green + blue * blue
}

pub fn overlay_image_preview(
    frame: &Frame,
    sky: &MaskLayer,
    horizon: &MaskLayer,
    flying: Option<&[u32]>,
    show_highlights: bool,
    show_shadows: bool,
    max_dimension: u32,
) -> Result<eframe::egui::ColorImage> {
    anyhow::ensure!(
        sky.width == horizon.width && sky.height == horizon.height,
        "mask overlay dimensions mismatch"
    );
    anyhow::ensure!(
        sky.width > 0 && sky.height > 0,
        "mask overlay dimensions must be non-zero"
    );
    let mask_pixel_count = (sky.width as usize)
        .checked_mul(sky.height as usize)
        .context("image dimensions overflow")?;
    anyhow::ensure!(
        sky.pixels.len() == mask_pixel_count && horizon.pixels.len() == mask_pixel_count,
        "mask overlay pixel count mismatch"
    );
    let [width, height] =
        crate::image::preview_dimensions(frame.width, frame.height, max_dimension);
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let source_y = (((2 * y as u64 + 1) * frame.height as u64) / (2 * height as u64))
            .min(frame.height as u64 - 1) as usize;
        for x in 0..width {
            let source_x = (((2 * x as u64 + 1) * frame.width as u64) / (2 * width as u64))
                .min(frame.width as u64 - 1) as usize;
            let source_offset = (source_y * frame.width as usize + source_x) * 4;
            let pixel = &frame.pixels[source_offset..source_offset + 4];
            let mask_y = (((2 * y as u64 + 1) * sky.height as u64) / (2 * height as u64))
                .min(sky.height as u64 - 1) as usize;
            let mask_x = (((2 * x as u64 + 1) * sky.width as u64) / (2 * width as u64))
                .min(sky.width as u64 - 1) as usize;
            let mask_index = mask_y * sky.width as usize + mask_x;
            let mut color = [0.0f32; 4];
            if show_highlights && pixel[..3].iter().any(|channel| *channel >= 0.995) {
                blend_overlay(&mut color, [255, 64, 48], 0.72);
            }
            if show_shadows && pixel[..3].iter().all(|channel| *channel <= 0.005) {
                blend_overlay(&mut color, [48, 128, 255], 0.72);
            }
            if sky.visible && sky.pixels[mask_index] > 0 {
                blend_overlay(
                    &mut color,
                    sky.color,
                    sky.pixels[mask_index] as f32 / u8::MAX as f32 * sky.opacity.clamp(0.0, 1.0),
                );
            }
            if horizon.visible && horizon.pixels[mask_index] > 0 {
                blend_overlay(
                    &mut color,
                    horizon.color,
                    horizon.pixels[mask_index] as f32 / u8::MAX as f32
                        * horizon.opacity.clamp(0.0, 1.0),
                );
            }
            if let Some(mask) = flying {
                let fly_index = (mask_y * frame.width as usize + mask_x).min(mask.len() - 1);
                if mask[fly_index] >= 200 {
                    blend_overlay(&mut color, [255, 40, 90], 0.8);
                }
            }
            let offset = (y * width + x) * 4;
            rgba[offset..offset + 4].copy_from_slice(&[
                to_u8(color[0]),
                to_u8(color[1]),
                to_u8(color[2]),
                to_u8(color[3]),
            ]);
        }
    }
    Ok(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [width, height],
        &rgba,
    ))
}

fn blend_overlay(destination: &mut [f32; 4], color: [u8; 3], alpha: f32) {
    let alpha = alpha.clamp(0.0, 1.0);
    let destination_alpha = destination[3];
    let output_alpha = alpha + destination_alpha * (1.0 - alpha);
    if output_alpha > 0.0 {
        for channel in 0..3 {
            let source = color[channel] as f32 / 255.0;
            destination[channel] = (source * alpha
                + destination[channel] * destination_alpha * (1.0 - alpha))
                / output_alpha;
        }
    }
    destination[3] = output_alpha;
}

fn to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * u8::MAX as f32).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brush_add_and_erase_respect_radius_and_image_bounds() {
        let mut mask = MaskLayer::new([255, 0, 0]);
        mask.ensure_dimensions(5, 5).unwrap();
        mask.paint_stroke((0, 0), (0, 0), 1, u8::MAX);
        assert_eq!(mask.pixels[0], u8::MAX);
        assert_eq!(mask.pixels[1], u8::MAX);
        assert_eq!(mask.pixels[6], 0);
        mask.paint_stroke((0, 0), (0, 0), 1, 0);
        assert_eq!(mask.pixels[0], 0);
        assert_eq!(mask.pixels[1], 0);
    }

    #[test]
    fn wide_brush_strokes_remain_continuous() {
        let mut mask = MaskLayer::new([255, 0, 0]);
        mask.ensure_dimensions(84, 20).unwrap();

        mask.paint_stroke((2, 10), (81, 10), 8, u8::MAX);

        assert!(
            mask.pixels[10 * 84 + 2..=10 * 84 + 81]
                .iter()
                .all(|value| *value == u8::MAX)
        );
    }

    #[test]
    fn autofill_stops_at_a_contrast_boundary() {
        let mut pixels = Vec::new();
        for _y in 0..4 {
            for x in 0..6 {
                let value = if x < 3 { 0.2 } else { 0.8 };
                pixels.extend([value, value, value, 1.0]);
            }
        }
        let frame = Frame::new(6, 4, pixels).unwrap();
        let mut mask = MaskLayer::new([0, 255, 0]);
        mask.ensure_dimensions(6, 4).unwrap();

        mask.autofill(&frame, (1, 1), 5, 0.1).unwrap();

        assert_eq!(mask.pixels[7], u8::MAX);
        assert_eq!(mask.pixels[8], u8::MAX);
        assert_eq!(mask.pixels[9], 0);
    }

    #[test]
    fn autofill_stops_at_chromatic_edges_with_similar_luminance() {
        let mut pixels = Vec::new();
        for _y in 0..4 {
            for x in 0..6 {
                if x < 3 {
                    pixels.extend([0.3, 0.3, 0.3, 1.0]);
                } else {
                    pixels.extend([0.7, 0.15, 0.19, 1.0]);
                }
            }
        }
        let frame = Frame::new(6, 4, pixels).unwrap();
        let mut mask = MaskLayer::new([0, 255, 0]);
        mask.ensure_dimensions(6, 4).unwrap();

        mask.autofill(&frame, (1, 1), 5, 0.1).unwrap();

        assert_eq!(mask.pixels[7], u8::MAX);
        assert_eq!(mask.pixels[8], u8::MAX);
        assert_eq!(mask.pixels[9], 0);
    }

    #[test]
    fn magic_wand_detects_sky_above_a_sloping_horizon() {
        let (width, height) = (96, 64);
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for x in 0..width {
                let horizon = 31 + x / 24;
                let color = if y < horizon {
                    let glow = y as f32 / height as f32 * 0.025;
                    [0.025 + glow, 0.035 + glow, 0.07 + glow]
                } else {
                    [0.025, 0.018, 0.012]
                };
                pixels.extend([color[0], color[1], color[2], 1.0]);
            }
        }
        let preview = Frame::new(width as u32, height as u32, pixels).unwrap();

        let mask = detect_sky_mask(&preview, width as u32, height as u32).unwrap();

        assert_eq!(mask.len(), width * height);
        for x in 0..width {
            assert_eq!(mask[10 * width + x], u8::MAX);
            assert_eq!(mask[55 * width + x], 0);
        }
        assert!(mask.iter().any(|value| *value > 0 && *value < u8::MAX));
    }

    #[test]
    fn magic_wand_accepts_mostly_sky_photo_with_thin_foreground() {
        let (width, height) = (100, 100);
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            for _x in 0..width {
                let color = if y < 95 {
                    let glow = y as f32 / height as f32 * 0.02;
                    [0.1 + glow, 0.1 + glow, 0.12 + glow]
                } else {
                    [0.02, 0.02, 0.02]
                };
                pixels.extend([color[0], color[1], color[2], 1.0]);
            }
        }
        let preview = Frame::new(width as u32, height as u32, pixels).unwrap();

        let mask = detect_sky_mask(&preview, width as u32, height as u32).unwrap();

        assert_eq!(mask[0], u8::MAX);
        assert_eq!(mask[10 * width], u8::MAX);
        assert_eq!(mask[99 * width], 0);
    }

    #[test]
    fn magic_wand_rejects_images_without_a_detectable_horizon() {
        let preview = Frame::new(32, 24, vec![0.1; 32 * 24 * 4]).unwrap();

        let error = detect_sky_mask(&preview, 32, 24).unwrap_err();

        assert!(error.to_string().contains("horizonte"));
    }

    #[test]
    fn refinement_is_identity_at_zero_and_contrast_aware() {
        let mut mask = MaskLayer::new([255, 0, 0]);
        mask.ensure_dimensions(4, 3).unwrap();
        mask.paint_stroke((0, 1), (0, 1), 1, u8::MAX);
        let uniform = Frame::new(4, 3, vec![0.2; 4 * 3 * 4]).unwrap();

        mask.refine(&uniform, 0.0).unwrap();
        let unchanged = mask.pixels.clone();
        mask.refine(&uniform, 1.0).unwrap();
        assert_ne!(mask.pixels, unchanged);
    }

    #[test]
    fn refinement_preserves_masks_across_chromatic_edges() {
        let mut pixels = Vec::new();
        for _y in 0..3 {
            for x in 0..4 {
                if x < 2 {
                    pixels.extend([0.3, 0.3, 0.3, 1.0]);
                } else {
                    pixels.extend([0.7, 0.15, 0.19, 1.0]);
                }
            }
        }
        let frame = Frame::new(4, 3, pixels).unwrap();
        let mut mask = MaskLayer::new([255, 0, 0]);
        mask.ensure_dimensions(4, 3).unwrap();
        for y in 0..3 {
            for x in 0..2 {
                mask.base_pixels[y * 4 + x] = u8::MAX;
            }
        }
        mask.pixels.copy_from_slice(&mask.base_pixels);

        mask.refine(&frame, 0.5).unwrap();

        assert_eq!(mask.pixels[5], u8::MAX);
    }

    #[test]
    fn brush_radii_round_trip_through_settings_file() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir()
            .join(format!("nebula-mask-settings-{unique}"))
            .join("brushes.ini");
        let expected = BrushSettings {
            add_radius: 17,
            erase_radius: 31,
            autofill_radius: 123,
        };

        expected.save(&path).unwrap();
        let loaded = BrushSettings::load(&path).unwrap();
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();

        assert_eq!(loaded, expected);
    }

    #[test]
    fn overlay_respects_visibility_and_opacity() {
        let frame = Frame::new(1, 1, vec![0.5, 0.5, 0.5, 1.0]).unwrap();
        let mut sky = MaskLayer::new([255, 0, 0]);
        sky.ensure_dimensions(1, 1).unwrap();
        sky.paint_stroke((0, 0), (0, 0), 1, u8::MAX);
        let mut horizon = MaskLayer::new([0, 255, 0]);
        horizon.ensure_dimensions(1, 1).unwrap();

        let overlay = overlay_image_preview(&frame, &sky, &horizon, None, false, false, 1).unwrap();
        assert_eq!(overlay.pixels[0].r(), overlay.pixels[0].a());
        assert!((110..=120).contains(&overlay.pixels[0].a()));
        sky.visible = false;
        let overlay = overlay_image_preview(&frame, &sky, &horizon, None, false, false, 1).unwrap();
        assert_eq!(overlay.pixels[0].a(), 0);
    }

    #[test]
    fn overlay_maps_full_resolution_masks_to_a_small_preview() {
        let frame = Frame::new(2, 1, [0.5, 0.5, 0.5, 1.0].repeat(2)).unwrap();
        let mut sky = MaskLayer::new([255, 0, 0]);
        sky.ensure_dimensions(4, 2).unwrap();
        sky.opacity = 1.0;
        sky.pixels[7] = u8::MAX;
        let mut horizon = MaskLayer::new([0, 255, 0]);
        horizon.ensure_dimensions(4, 2).unwrap();

        let overlay = overlay_image_preview(&frame, &sky, &horizon, None, false, false, 2).unwrap();

        assert_eq!(overlay.size, [2, 1]);
        assert_eq!(overlay.pixels[0].a(), 0);
        assert_eq!(overlay.pixels[1].r(), 255);
        assert_eq!(overlay.pixels[1].a(), 255);
    }

    #[test]
    fn clearing_one_mask_keeps_the_other_layer() {
        let mut sky = MaskLayer::new([0, 0, 255]);
        let mut horizon = MaskLayer::new([255, 0, 0]);
        sky.ensure_dimensions(1, 1).unwrap();
        horizon.ensure_dimensions(1, 1).unwrap();
        sky.paint_stroke((0, 0), (0, 0), 1, u8::MAX);
        horizon.paint_stroke((0, 0), (0, 0), 1, u8::MAX);

        sky.clear();

        assert_eq!(sky.pixels[0], 0);
        assert_eq!(horizon.pixels[0], u8::MAX);
    }

    #[test]
    fn highlight_and_shadow_clipping_overlays_toggle_independently() {
        let highlights = Frame::new(1, 1, vec![1.0, 0.5, 0.5, 1.0]).unwrap();
        let shadows = Frame::new(1, 1, vec![0.0, 0.003, 0.0, 1.0]).unwrap();
        let mut sky = MaskLayer::new([0, 0, 255]);
        let mut horizon = MaskLayer::new([255, 0, 0]);
        sky.ensure_dimensions(1, 1).unwrap();
        horizon.ensure_dimensions(1, 1).unwrap();

        let highlight_overlay =
            overlay_image_preview(&highlights, &sky, &horizon, None, true, false, 1).unwrap();
        let shadow_overlay =
            overlay_image_preview(&shadows, &sky, &horizon, None, false, true, 1).unwrap();

        assert!(highlight_overlay.pixels[0].a() > 0);
        assert!(shadow_overlay.pixels[0].a() > 0);
        assert_eq!(
            overlay_image_preview(&highlights, &sky, &horizon, None, false, false, 1)
                .unwrap()
                .pixels[0]
                .a(),
            0
        );
        assert_eq!(
            overlay_image_preview(&shadows, &sky, &horizon, None, false, false, 1)
                .unwrap()
                .pixels[0]
                .a(),
            0
        );
    }
}
