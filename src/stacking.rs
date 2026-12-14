use anyhow::{Context, Result};
use std::collections::HashSet;

use crate::gpu::Frame;

const MAX_STARS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackMode {
    Sky,
    Trails,
    /// Nebulb "procesado completo": primary aligned sky stack plus a
    /// secondary trail composition from the same set.
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundMask {
    pub horizon: f32,
    pub feather: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimilarityTransform {
    scale: f32,
    cos_angle: f32,
    sin_angle: f32,
    translate_x: f32,
    translate_y: f32,
}

impl Default for SimilarityTransform {
    fn default() -> Self {
        Self {
            scale: 1.0,
            cos_angle: 1.0,
            sin_angle: 0.0,
            translate_x: 0.0,
            translate_y: 0.0,
        }
    }
}

impl SimilarityTransform {
    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (
            self.scale * (self.cos_angle * x - self.sin_angle * y) + self.translate_x,
            self.scale * (self.sin_angle * x + self.cos_angle * y) + self.translate_y,
        )
    }
}

pub fn estimate_transforms(
    frames: &[Frame],
    align_stars: bool,
) -> Result<Vec<SimilarityTransform>> {
    anyhow::ensure!(!frames.is_empty(), "no frames to stack");
    let width = frames[0].width;
    let height = frames[0].height;
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .context("image dimensions overflow")?;
    let mask_words_per_frame = pixel_count.div_ceil(32);

    for frame in frames {
        anyhow::ensure!(
            frame.width == width && frame.height == height,
            "frame dimensions mismatch"
        );
        if let Some(mask) = &frame.valid_mask {
            anyhow::ensure!(
                mask.len() == mask_words_per_frame,
                "frame validity mask size mismatch"
            );
        }
    }

    let transforms = if align_stars {
        find_transforms(frames)?
    } else {
        vec![SimilarityTransform::default(); frames.len()]
    };
    Ok(transforms)
}

pub fn prepare_tile(
    frames: &[Frame],
    transforms: &[SimilarityTransform],
    start_pixel: usize,
    end_pixel: usize,
    pixels: &mut Vec<f32>,
    masks: &mut Vec<u32>,
    output_mask: &mut [u32],
) -> Result<()> {
    anyhow::ensure!(
        frames.len() == transforms.len(),
        "frame alignment count mismatch"
    );
    let width = frames[0].width as usize;
    let pixel_count = width
        .checked_mul(frames[0].height as usize)
        .context("image dimensions overflow")?;
    anyhow::ensure!(
        start_pixel < end_pixel && end_pixel <= pixel_count,
        "invalid stack tile range"
    );
    let tile_pixels = end_pixel - start_pixel;
    let tile_mask_words = tile_pixels.div_ceil(32);
    anyhow::ensure!(
        output_mask.len() == pixel_count.div_ceil(32),
        "output validity mask size mismatch"
    );
    pixels.clear();
    masks.clear();

    for (frame, transform) in frames.iter().zip(transforms) {
        let frame_mask_start = masks.len();
        masks.resize(frame_mask_start + tile_mask_words, 0);

        if *transform == SimilarityTransform::default() {
            pixels.extend_from_slice(&frame.pixels[start_pixel * 4..end_pixel * 4]);
            for tile_pixel in 0..tile_pixels {
                if frame_pixel_valid(frame, start_pixel + tile_pixel) {
                    set_mask_bit(&mut masks[frame_mask_start..], tile_pixel);
                }
            }
        } else {
            append_warped_range(
                frame,
                *transform,
                start_pixel,
                end_pixel,
                pixels,
                &mut masks[frame_mask_start..],
            );
        }

        for tile_pixel in 0..tile_pixels {
            if mask_bit_is_set(&masks[frame_mask_start..], tile_pixel) {
                set_mask_bit(output_mask, start_pixel + tile_pixel);
            }
        }
    }
    Ok(())
}

fn find_transforms(frames: &[Frame]) -> Result<Vec<SimilarityTransform>> {
    if frames.len() == 1 {
        return Ok(vec![SimilarityTransform::default()]);
    }
    let reference = detect_stars(&frames[0]);
    anyhow::ensure!(
        reference.len() >= 3,
        "no se detectaron suficientes estrellas en la primera imagen para alinear"
    );

    let mut transforms = Vec::with_capacity(frames.len());
    transforms.push(SimilarityTransform::default());
    for (index, frame) in frames.iter().enumerate().skip(1) {
        let current = detect_stars(frame);
        let transform = estimate_similarity(&reference, &current)
            .with_context(|| format!("no se pudo alinear la imagen {}", index + 1))?;
        transforms.push(transform);
    }
    Ok(transforms)
}

#[derive(Clone, Copy)]
struct Star {
    x: f32,
    y: f32,
    brightness: f32,
}

fn detect_stars(frame: &Frame) -> Vec<Star> {
    if frame.width < 3 || frame.height < 3 {
        return Vec::new();
    }
    let width = frame.width as usize;
    let height = frame.height as usize;
    let luminance = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| 0.2126 * rgba[0] + 0.7152 * rgba[1] + 0.0722 * rgba[2])
        .collect::<Vec<_>>();
    let mut candidates = Vec::new();

    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let index = y * width + x;
            if !frame_pixel_valid(frame, index) {
                continue;
            }
            let peak = luminance[index];
            if !peak.is_finite() || peak <= 1e-6 {
                continue;
            }
            let mut local_min = peak;
            let mut is_peak = true;
            for ny in y - 1..=y + 1 {
                for nx in x - 1..=x + 1 {
                    if nx == x && ny == y {
                        continue;
                    }
                    let neighbor_index = ny * width + nx;
                    let neighbor = luminance[neighbor_index];
                    local_min = local_min.min(neighbor);
                    if neighbor > peak || (neighbor == peak && neighbor_index < index) {
                        is_peak = false;
                    }
                }
            }
            if !is_peak || peak - local_min < (peak.abs() * 0.02).max(1e-6) {
                continue;
            }

            let background = local_min;
            let mut weight_sum = 0.0;
            let mut weighted_x = 0.0;
            let mut weighted_y = 0.0;
            for ny in y.saturating_sub(2)..=(y + 2).min(height - 1) {
                for nx in x.saturating_sub(2)..=(x + 2).min(width - 1) {
                    let value = (luminance[ny * width + nx] - background).max(0.0);
                    weight_sum += value;
                    weighted_x += nx as f32 * value;
                    weighted_y += ny as f32 * value;
                }
            }
            if weight_sum > 0.0 {
                candidates.push(Star {
                    x: weighted_x / weight_sum,
                    y: weighted_y / weight_sum,
                    brightness: peak,
                });
            }
        }
    }

    candidates.sort_by(|a, b| b.brightness.total_cmp(&a.brightness));
    candidates.truncate(MAX_STARS);
    candidates
}

fn estimate_similarity(reference: &[Star], current: &[Star]) -> Result<SimilarityTransform> {
    anyhow::ensure!(
        reference.len() >= 3,
        "no se detectaron suficientes estrellas en la referencia"
    );
    anyhow::ensure!(current.len() >= 3, "no se detectaron suficientes estrellas");
    let reference_anchors = reference.iter().take(12).copied().collect::<Vec<_>>();
    let current_anchors = current.iter().take(12).copied().collect::<Vec<_>>();
    let reference_sample = &reference[..reference.len().min(32)];
    let current_sample = &current[..current.len().min(32)];
    let mut best = None::<(usize, f32, SimilarityTransform)>;

    for first_ref in 0..reference_anchors.len() {
        for second_ref in first_ref + 1..reference_anchors.len() {
            let source_a = reference_anchors[first_ref];
            let source_b = reference_anchors[second_ref];
            let source_distance = (source_b.x - source_a.x).hypot(source_b.y - source_a.y);
            if source_distance < 4.0 {
                continue;
            }
            for first_current in 0..current_anchors.len() {
                for second_current in first_current + 1..current_anchors.len() {
                    let current_a = current_anchors[first_current];
                    let current_b = current_anchors[second_current];
                    for (target_a, target_b) in [(current_a, current_b), (current_b, current_a)] {
                        let Some(candidate) =
                            fit_pair(source_a, source_b, target_a, target_b, source_distance)
                        else {
                            continue;
                        };
                        if !(0.7..=1.4).contains(&candidate.scale) {
                            continue;
                        }
                        let (inliers, error) =
                            score_transform(candidate, reference_sample, current_sample);
                        if best.as_ref().is_none_or(|(best_inliers, best_error, _)| {
                            inliers > *best_inliers
                                || (inliers == *best_inliers && error < *best_error)
                        }) {
                            best = Some((inliers, error, candidate));
                        }
                    }
                }
            }
        }
    }

    let (inliers, _, mut transform) =
        best.context("no se encontró una transformación compatible entre estrellas")?;
    anyhow::ensure!(
        inliers >= 3,
        "coincidencias de estrellas insuficientes ({inliers})"
    );
    for _ in 0..2 {
        let matches = match_stars(transform, reference, current, 4.0);
        anyhow::ensure!(
            matches.len() >= 3,
            "coincidencias de estrellas insuficientes ({})",
            matches.len()
        );
        transform = fit_matches(&matches)?;
    }
    Ok(transform)
}

fn fit_pair(
    source_a: Star,
    source_b: Star,
    target_a: Star,
    target_b: Star,
    source_distance: f32,
) -> Option<SimilarityTransform> {
    let source_x = source_b.x - source_a.x;
    let source_y = source_b.y - source_a.y;
    let target_x = target_b.x - target_a.x;
    let target_y = target_b.y - target_a.y;
    let target_distance = target_x.hypot(target_y);
    if target_distance < 4.0 {
        return None;
    }
    let scale = target_distance / source_distance;
    let cos_angle =
        (source_x * target_x + source_y * target_y) / (source_distance * target_distance);
    let sin_angle =
        (source_x * target_y - source_y * target_x) / (source_distance * target_distance);
    let initial = SimilarityTransform {
        scale,
        cos_angle,
        sin_angle,
        translate_x: 0.0,
        translate_y: 0.0,
    };
    let (mapped_x, mapped_y) = initial.apply(source_a.x, source_a.y);
    Some(SimilarityTransform {
        translate_x: target_a.x - mapped_x,
        translate_y: target_a.y - mapped_y,
        ..initial
    })
}

fn score_transform(
    transform: SimilarityTransform,
    reference: &[Star],
    current: &[Star],
) -> (usize, f32) {
    let mut inliers = 0;
    let mut total_error = 0.0;
    let max_distance_squared = 3.5 * 3.5;
    for source in reference {
        let (x, y) = transform.apply(source.x, source.y);
        let nearest = current
            .iter()
            .map(|target| (target.x - x).powi(2) + (target.y - y).powi(2))
            .min_by(f32::total_cmp)
            .unwrap_or(f32::INFINITY);
        if nearest <= max_distance_squared {
            inliers += 1;
            total_error += nearest;
        }
    }
    (inliers, total_error)
}

fn match_stars(
    transform: SimilarityTransform,
    reference: &[Star],
    current: &[Star],
    radius: f32,
) -> Vec<(Star, Star)> {
    let mut used = HashSet::new();
    let mut matches = Vec::new();
    for source in reference {
        let (x, y) = transform.apply(source.x, source.y);
        let nearest = current
            .iter()
            .enumerate()
            .filter(|(index, _)| !used.contains(index))
            .map(|(index, target)| {
                (
                    index,
                    target,
                    (target.x - x).powi(2) + (target.y - y).powi(2),
                )
            })
            .filter(|(_, _, distance)| *distance <= radius * radius)
            .min_by(|a, b| a.2.total_cmp(&b.2));
        if let Some((index, target, _)) = nearest {
            used.insert(index);
            matches.push((*source, *target));
        }
    }
    matches
}

fn fit_matches(matches: &[(Star, Star)]) -> Result<SimilarityTransform> {
    let count = matches.len() as f32;
    let source_mean_x = matches.iter().map(|(source, _)| source.x).sum::<f32>() / count;
    let source_mean_y = matches.iter().map(|(source, _)| source.y).sum::<f32>() / count;
    let target_mean_x = matches.iter().map(|(_, target)| target.x).sum::<f32>() / count;
    let target_mean_y = matches.iter().map(|(_, target)| target.y).sum::<f32>() / count;
    let mut denominator = 0.0;
    let mut a = 0.0;
    let mut b = 0.0;
    for (source, target) in matches {
        let x = source.x - source_mean_x;
        let y = source.y - source_mean_y;
        let target_x = target.x - target_mean_x;
        let target_y = target.y - target_mean_y;
        denominator += x * x + y * y;
        a += x * target_x + y * target_y;
        b += x * target_y - y * target_x;
    }
    anyhow::ensure!(denominator > 1e-6, "estrellas coincidentes degeneradas");
    a /= denominator;
    b /= denominator;
    let scale = a.hypot(b);
    anyhow::ensure!(
        scale.is_finite() && scale > 0.0,
        "escala de alineación inválida"
    );
    Ok(SimilarityTransform {
        scale,
        cos_angle: a / scale,
        sin_angle: b / scale,
        translate_x: target_mean_x - a * source_mean_x + b * source_mean_y,
        translate_y: target_mean_y - b * source_mean_x - a * source_mean_y,
    })
}

fn append_warped_range(
    frame: &Frame,
    transform: SimilarityTransform,
    start_pixel: usize,
    end_pixel: usize,
    output: &mut Vec<f32>,
    mask: &mut [u32],
) {
    let width = frame.width as usize;
    for pixel_index in start_pixel..end_pixel {
        let x = pixel_index % width;
        let y = pixel_index / width;
        let (source_x, source_y) = transform.apply(x as f32, y as f32);
        let tile_pixel = pixel_index - start_pixel;
        if let Some(rgba) = sample_bilinear(frame, source_x, source_y) {
            output.extend_from_slice(&rgba);
            set_mask_bit(mask, tile_pixel);
        } else {
            output.extend_from_slice(&[0.0; 4]);
        }
    }
}

fn sample_bilinear(frame: &Frame, x: f32, y: f32) -> Option<[f32; 4]> {
    if !x.is_finite()
        || !y.is_finite()
        || x < 0.0
        || y < 0.0
        || x > frame.width.saturating_sub(1) as f32
        || y > frame.height.saturating_sub(1) as f32
    {
        return None;
    }
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(frame.width as usize - 1);
    let y1 = (y0 + 1).min(frame.height as usize - 1);
    let width = frame.width as usize;
    let indices = [
        y0 * width + x0,
        y0 * width + x1,
        y1 * width + x0,
        y1 * width + x1,
    ];
    if indices
        .iter()
        .any(|&index| !frame_pixel_valid(frame, index))
    {
        return None;
    }
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let mut result = [0.0; 4];
    for (index, weight) in indices.into_iter().zip(weights) {
        let source = &frame.pixels[index * 4..index * 4 + 4];
        for channel in 0..4 {
            result[channel] += source[channel] * weight;
        }
    }
    Some(result)
}

pub fn freeze_ground(stacked: &mut Frame, reference: &Frame, mask: GroundMask) -> Result<()> {
    anyhow::ensure!(
        stacked.width == reference.width && stacked.height == reference.height,
        "ground mask reference dimensions mismatch"
    );
    anyhow::ensure!(
        mask.horizon.is_finite()
            && (0.0..=1.0).contains(&mask.horizon)
            && mask.feather.is_finite()
            && (0.0..=0.25).contains(&mask.feather),
        "invalid ground mask parameters"
    );
    for y in 0..stacked.height as usize {
        let position = (y as f32 + 0.5) / stacked.height as f32;
        let ground_weight = if mask.feather == 0.0 {
            if position >= mask.horizon { 1.0 } else { 0.0 }
        } else {
            let start = mask.horizon - mask.feather * 0.5;
            let end = mask.horizon + mask.feather * 0.5;
            let t = ((position - start) / (end - start)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        for x in 0..stacked.width as usize {
            let pixel = y * stacked.width as usize + x;
            if !frame_pixel_valid(reference, pixel) {
                continue;
            }
            let offset = pixel * 4;
            for channel in 0..4 {
                stacked.pixels[offset + channel] = stacked.pixels[offset + channel]
                    * (1.0 - ground_weight)
                    + reference.pixels[offset + channel] * ground_weight;
            }
        }
    }
    Ok(())
}

pub fn apply_sky_mask(stacked: &mut Frame, reference: &Frame, mask: &[u8]) -> Result<()> {
    anyhow::ensure!(
        stacked.width == reference.width && stacked.height == reference.height,
        "sky mask reference dimensions mismatch"
    );
    let pixel_count = (stacked.width as usize)
        .checked_mul(stacked.height as usize)
        .context("image dimensions overflow")?;
    anyhow::ensure!(mask.len() == pixel_count, "sky mask size mismatch");
    for (pixel_index, weight) in mask.iter().copied().enumerate() {
        let offset = pixel_index * 4;
        if weight == 0 {
            stacked.pixels[offset..offset + 4]
                .copy_from_slice(&reference.pixels[offset..offset + 4]);
            continue;
        }
        if weight == u8::MAX {
            continue;
        }
        let weight = weight as f32 / u8::MAX as f32;
        for channel in 0..4 {
            stacked.pixels[offset + channel] = reference.pixels[offset + channel] * (1.0 - weight)
                + stacked.pixels[offset + channel] * weight;
        }
    }
    Ok(())
}

fn frame_pixel_valid(frame: &Frame, pixel_index: usize) -> bool {
    frame
        .valid_mask
        .as_ref()
        .is_none_or(|mask| mask[pixel_index / 32] & (1 << (pixel_index % 32)) != 0)
}

fn set_mask_bit(mask: &mut [u32], pixel_index: usize) {
    mask[pixel_index / 32] |= 1 << (pixel_index % 32);
}

pub fn mask_is_full(mask: &[u32], pixel_count: usize) -> bool {
    mask.iter().enumerate().all(|(word_index, word)| {
        let remaining = pixel_count.saturating_sub(word_index * 32);
        let expected = if remaining >= 32 {
            u32::MAX
        } else if remaining == 0 {
            0
        } else {
            (1u32 << remaining) - 1
        };
        *word == expected
    })
}

fn mask_bit_is_set(mask: &[u32], pixel_index: usize) -> bool {
    mask[pixel_index / 32] & (1 << (pixel_index % 32)) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn star_frame(width: u32, height: u32, stars: &[(u32, u32)]) -> Frame {
        let mut pixels = vec![0.0; width as usize * height as usize * 4];
        for (index, &(x, y)) in stars.iter().enumerate() {
            let offset = (y as usize * width as usize + x as usize) * 4;
            let brightness = 0.5 + index as f32 * 0.03;
            pixels[offset..offset + 4].copy_from_slice(&[brightness, brightness, brightness, 1.0]);
        }
        Frame::new(width, height, pixels).unwrap()
    }

    #[test]
    fn estimates_translation_as_a_similarity_transform() {
        let stars = [(5, 6), (12, 8), (21, 7), (8, 20), (17, 18), (25, 23)];
        let reference = star_frame(32, 32, &stars);
        let shifted = stars
            .iter()
            .map(|&(x, y)| (x + 3, y - 2))
            .collect::<Vec<_>>();
        let current = star_frame(32, 32, &shifted);

        let transform =
            estimate_similarity(&detect_stars(&reference), &detect_stars(&current)).unwrap();
        let (x, y) = transform.apply(5.0, 6.0);
        assert!((x - 8.0).abs() < 1e-4);
        assert!((y - 4.0).abs() < 1e-4);
        assert!((transform.scale - 1.0).abs() < 1e-4);
        assert!(transform.sin_angle.abs() < 1e-4);
    }

    #[test]
    fn estimates_rotation_and_scale_from_star_pairs() {
        let stars = [
            (5, 6),
            (12, 8),
            (21, 7),
            (8, 20),
            (17, 18),
            (25, 23),
            (23, 13),
        ];
        let reference = star_frame(32, 32, &stars);
        let angle = 6.0_f32.to_radians();
        let scale = 1.05;
        let transform = SimilarityTransform {
            scale,
            cos_angle: angle.cos(),
            sin_angle: angle.sin(),
            translate_x: 18.0 - scale * (angle.cos() * 16.0 - angle.sin() * 16.0),
            translate_y: 15.0 - scale * (angle.sin() * 16.0 + angle.cos() * 16.0),
        };
        let shifted = stars
            .iter()
            .map(|&(x, y)| {
                let (x, y) = transform.apply(x as f32, y as f32);
                (x.round() as u32, y.round() as u32)
            })
            .collect::<Vec<_>>();
        let current = star_frame(32, 32, &shifted);
        let estimated =
            estimate_similarity(&detect_stars(&reference), &detect_stars(&current)).unwrap();

        assert!((estimated.scale - scale).abs() < 0.02);
        assert!((estimated.sin_angle - angle.sin()).abs() < 0.02);
        for &(x, y) in &stars {
            let expected = transform.apply(x as f32, y as f32);
            let actual = estimated.apply(x as f32, y as f32);
            assert!((expected.0 - actual.0).hypot(expected.1 - actual.1) < 1.5);
        }
    }

    #[test]
    fn translated_frame_marks_exposed_border_as_invalid() {
        let source = star_frame(8, 8, &[]);
        let mut pixels = Vec::new();
        let mut mask = vec![0; 2];
        append_warped_range(
            &source,
            SimilarityTransform {
                translate_x: 2.0,
                translate_y: 1.0,
                ..SimilarityTransform::default()
            },
            0,
            64,
            &mut pixels,
            &mut mask,
        );

        assert_ne!(mask[0] & 1, 0);
        assert_eq!(mask[0] & (1 << 6), 0);
        assert_ne!(mask[1] & 1, 0);
        assert_eq!(mask[1] & 0xff00_0000, 0);
    }

    #[test]
    fn aligned_input_mask_excludes_pixels_without_source_coverage() {
        let stars = [(5, 6), (12, 8), (21, 7), (8, 20), (17, 18), (25, 23)];
        let reference = star_frame(32, 32, &stars);
        let shifted = stars
            .iter()
            .map(|&(x, y)| (x + 3, y - 2))
            .collect::<Vec<_>>();
        let current = star_frame(32, 32, &shifted);

        let frames = [reference, current];
        let transforms = estimate_transforms(&frames, true).unwrap();
        let mut pixels = Vec::new();
        let mut masks = Vec::new();
        let mut output_mask = vec![0; 32];
        prepare_tile(
            &frames,
            &transforms,
            0,
            32 * 32,
            &mut pixels,
            &mut masks,
            &mut output_mask,
        )
        .unwrap();
        let shifted_mask = &masks[32..];
        assert_eq!(shifted_mask[0] & 1, 0);
        assert_ne!(shifted_mask[2] & (1 << 4), 0);
        assert!(mask_is_full(&output_mask, 32 * 32));
    }

    #[test]
    fn packing_adjacent_tiles_matches_the_complete_frame() {
        let frame = star_frame(8, 8, &[(2, 2), (5, 5)]);
        let frames = [frame];
        let transforms = estimate_transforms(&frames, false).unwrap();
        let mut complete_pixels = Vec::new();
        let mut complete_masks = Vec::new();
        let mut complete_output_mask = vec![0; 2];
        prepare_tile(
            &frames,
            &transforms,
            0,
            64,
            &mut complete_pixels,
            &mut complete_masks,
            &mut complete_output_mask,
        )
        .unwrap();

        let mut tiled_pixels = Vec::new();
        let mut tiled_masks = Vec::new();
        let mut tiled_output_mask = vec![0; 2];
        let mut tile_pixels = Vec::new();
        let mut tile_masks = Vec::new();
        for (start, end) in [(0, 32), (32, 64)] {
            prepare_tile(
                &frames,
                &transforms,
                start,
                end,
                &mut tile_pixels,
                &mut tile_masks,
                &mut tiled_output_mask,
            )
            .unwrap();
            tiled_pixels.extend_from_slice(&tile_pixels);
            tiled_masks.extend_from_slice(&tile_masks);
        }

        assert_eq!(tiled_pixels, complete_pixels);
        assert_eq!(tiled_masks, complete_masks);
        assert_eq!(tiled_output_mask, complete_output_mask);
    }

    #[test]
    fn frozen_ground_uses_reference_below_horizon_and_keeps_sky_stack() {
        let reference = Frame::new(1, 4, vec![0.2; 16]).unwrap();
        let mut stacked = Frame::new(1, 4, vec![0.8; 16]).unwrap();
        freeze_ground(
            &mut stacked,
            &reference,
            GroundMask {
                horizon: 0.5,
                feather: 0.0,
            },
        )
        .unwrap();

        assert_eq!(stacked.pixels[0], 0.8);
        assert_eq!(stacked.pixels[4], 0.8);
        assert_eq!(stacked.pixels[8], 0.2);
        assert_eq!(stacked.pixels[12], 0.2);
    }

    #[test]
    fn feathered_ground_mask_blends_only_across_the_horizon() {
        let reference = Frame::new(1, 8, vec![0.2; 32]).unwrap();
        let mut stacked = Frame::new(1, 8, vec![0.8; 32]).unwrap();
        freeze_ground(
            &mut stacked,
            &reference,
            GroundMask {
                horizon: 0.5,
                feather: 0.25,
            },
        )
        .unwrap();

        assert_eq!(stacked.pixels[0], 0.8);
        assert!(stacked.pixels[12] < 0.8 && stacked.pixels[12] > 0.2);
        assert!(stacked.pixels[16] < stacked.pixels[12]);
        assert_eq!(stacked.pixels[28], 0.2);
    }

    #[test]
    fn sky_mask_selects_between_reference_and_stacked_pixels() {
        let mut stacked = Frame::new(2, 1, vec![0.8; 8]).unwrap();
        let reference = Frame::new(2, 1, vec![0.2; 8]).unwrap();

        apply_sky_mask(&mut stacked, &reference, &[0, u8::MAX]).unwrap();

        assert_eq!(&stacked.pixels[..4], &[0.2; 4]);
        assert_eq!(&stacked.pixels[4..], &[0.8; 4]);
    }
}
