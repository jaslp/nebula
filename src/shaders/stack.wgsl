struct Params {
    num_frames: u32,
    sigma: f32,
    mask_words_per_frame: u32,
    mode: u32,
    tile_pixels: u32,
    flying_enabled: u32,
    flying_sensitivity: f32,
    fading_enabled: u32,
    fading_method: u32,
    _padding: u32,
}

@group(0) @binding(0) var<storage, read> frames: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var<storage, read> masks: array<u32>;
@group(0) @binding(4) var<storage, read_write> flying_counter: array<atomic<u32>>;
@group(0) @binding(5) var<storage, read_write> flying_mask: array<u32>;

fn is_valid(frame_index: u32, pixel_index: u32) -> bool {
    let word_index = frame_index * params.mask_words_per_frame + pixel_index / 32u;
    let bit = pixel_index % 32u;
    return (masks[word_index] & (1u << bit)) != 0u;
}

fn luminance(color: vec4<f32>) -> f32 {
    return 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
}

fn median3(a: f32, b: f32, c: f32) -> f32 {
    return max(min(a, b), min(max(a, b), c));
}

fn median3_vec4(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>) -> vec4<f32> {
    return max(min(a, b), min(max(a, b), c));
}

// Nebulb StarTrails Fading (inferred): progressive fade-in envelope over frame
// position. method 0 = linear, 1 = cosine (smoothstep). Earlier frames contribute
// less, so the trail "fades in" across the sequence.
fn fade_weight(i: u32, num_frames: u32, method: u32) -> f32 {
    if (num_frames <= 1u) {
        return 1.0;
    }
    let t = f32(i) / f32(num_frames - 1u);
    if (method == 1u) {
        return t * t * (3.0 - 2.0 * t);
    }
    return t;
}

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pixel_index = gid.x;
    if (pixel_index >= params.tile_pixels) {
        return;
    }

    let output_index = pixel_index * 4u;
    let frame_stride = params.tile_pixels * 4u;

    if (params.mode == 1u) {
        let fading_on = params.fading_enabled != 0u;
        var brightest = vec4<f32>(0.0);
        var found = false;
        for (var i = 0u; i < params.num_frames; i++) {
            if (!is_valid(i, pixel_index)) {
                continue;
            }
            let base = i * frame_stride + output_index;
            var color = vec4<f32>(
                frames[base],
                frames[base + 1u],
                frames[base + 2u],
                frames[base + 3u]
            );
            if (fading_on) {
                color = color * fade_weight(i, params.num_frames, params.fading_method);
            }
            if (!found) {
                brightest = color;
                found = true;
            } else {
                brightest = max(brightest, color);
            }
        }
        output[output_index] = brightest.r;
        output[output_index + 1u] = brightest.g;
        output[output_index + 2u] = brightest.b;
        output[output_index + 3u] = brightest.a;
        return;
    }

    var group_sum_0 = vec4<f32>(0.0);
    var group_sum_1 = vec4<f32>(0.0);
    var group_sum_2 = vec4<f32>(0.0);
    var group_count_0 = 0u;
    var group_count_1 = 0u;
    var group_count_2 = 0u;

    for (var i = 0u; i < params.num_frames; i++) {
        if (!is_valid(i, pixel_index)) {
            continue;
        }
        let base = i * frame_stride + output_index;
        let color = vec4<f32>(
            frames[base],
            frames[base + 1u],
            frames[base + 2u],
            frames[base + 3u]
        );
        switch i % 3u {
            case 0u: {
                group_sum_0 += color;
                group_count_0++;
            }
            case 1u: {
                group_sum_1 += color;
                group_count_1++;
            }
            default: {
                group_sum_2 += color;
                group_count_2++;
            }
        }
    }

    let valid_count = group_count_0 + group_count_1 + group_count_2;
    if (valid_count == 0u) {
        output[output_index] = 0.0;
        output[output_index + 1u] = 0.0;
        output[output_index + 2u] = 0.0;
        output[output_index + 3u] = 0.0;
        return;
    }

    let group_mean_0 = group_sum_0 / f32(max(group_count_0, 1u));
    let group_mean_1 = group_sum_1 / f32(max(group_count_1, 1u));
    let group_mean_2 = group_sum_2 / f32(max(group_count_2, 1u));
    var center = vec4<f32>(0.0);
    var center_luminance = 0.0;
    var usable_groups = 0u;

    if (group_count_0 > 0u) {
        center = group_mean_0;
        center_luminance = luminance(group_mean_0);
        usable_groups++;
    }
    if (group_count_1 > 0u) {
        if (usable_groups == 0u) {
            center = group_mean_1;
            center_luminance = luminance(group_mean_1);
        } else {
            center = (center + group_mean_1) * 0.5;
            center_luminance = (center_luminance + luminance(group_mean_1)) * 0.5;
        }
        usable_groups++;
    }
    if (group_count_2 > 0u) {
        if (usable_groups == 0u) {
            center = group_mean_2;
            center_luminance = luminance(group_mean_2);
        } else if (usable_groups == 1u) {
            center = (center + group_mean_2) * 0.5;
            center_luminance = (center_luminance + luminance(group_mean_2)) * 0.5;
        } else {
            center = median3_vec4(group_mean_0, group_mean_1, group_mean_2);
            center_luminance = median3(
                luminance(group_mean_0),
                luminance(group_mean_1),
                luminance(group_mean_2)
            );
        }
        usable_groups++;
    }

    var square_sum_0 = 0.0;
    var square_sum_1 = 0.0;
    var square_sum_2 = 0.0;
    for (var i = 0u; i < params.num_frames; i++) {
        if (!is_valid(i, pixel_index)) {
            continue;
        }
        let base = i * frame_stride + output_index;
        let color = vec4<f32>(
            frames[base],
            frames[base + 1u],
            frames[base + 2u],
            frames[base + 3u]
        );
        let sample_luminance = luminance(color);
        switch i % 3u {
            case 0u: {
                let delta = sample_luminance - luminance(group_mean_0);
                square_sum_0 += delta * delta;
            }
            case 1u: {
                let delta = sample_luminance - luminance(group_mean_1);
                square_sum_1 += delta * delta;
            }
            default: {
                let delta = sample_luminance - luminance(group_mean_2);
                square_sum_2 += delta * delta;
            }
        }
    }

    let scale_0 = sqrt(square_sum_0 / f32(max(group_count_0, 1u)));
    let scale_1 = sqrt(square_sum_1 / f32(max(group_count_1, 1u)));
    let scale_2 = sqrt(square_sum_2 / f32(max(group_count_2, 1u)));
    var robust_scale = 0.0;
    if (group_count_0 > 0u && group_count_1 > 0u && group_count_2 > 0u) {
        robust_scale = median3(scale_0, scale_1, scale_2);
    } else if (group_count_0 > 0u && group_count_1 > 0u) {
        robust_scale = (scale_0 + scale_1) * 0.5;
    } else if (group_count_0 > 0u && group_count_2 > 0u) {
        robust_scale = (scale_0 + scale_2) * 0.5;
    } else if (group_count_1 > 0u && group_count_2 > 0u) {
        robust_scale = (scale_1 + scale_2) * 0.5;
    } else if (group_count_0 > 0u) {
        robust_scale = scale_0;
    } else if (group_count_1 > 0u) {
        robust_scale = scale_1;
    } else {
        robust_scale = scale_2;
    }

    let can_clip = group_count_0 >= 2u && group_count_1 >= 2u && group_count_2 >= 2u;
    let initial_threshold = max(
        params.sigma * robust_scale,
        abs(center_luminance) * 1e-6 + 1e-7
    );
    var clip_low = center_luminance - initial_threshold;
    var clip_high = center_luminance + initial_threshold;
    if (can_clip) {
        for (var iteration = 0u; iteration < 2u; iteration++) {
            var luminance_sum = 0.0;
            var luminance_square_sum = 0.0;
            var clipped_count = 0u;
            for (var i = 0u; i < params.num_frames; i++) {
                if (!is_valid(i, pixel_index)) {
                    continue;
                }
                let base = i * frame_stride + output_index;
                let color = vec4<f32>(
                    frames[base],
                    frames[base + 1u],
                    frames[base + 2u],
                    frames[base + 3u]
                );
                let sample_luminance = luminance(color);
                if (sample_luminance >= clip_low && sample_luminance <= clip_high) {
                    luminance_sum += sample_luminance;
                    luminance_square_sum += sample_luminance * sample_luminance;
                    clipped_count++;
                }
            }
            if (clipped_count < 2u) {
                break;
            }
            let clipped_mean = luminance_sum / f32(clipped_count);
            let clipped_variance = max(
                luminance_square_sum / f32(clipped_count) - clipped_mean * clipped_mean,
                0.0
            );
            let clipped_threshold = max(
                params.sigma * sqrt(clipped_variance),
                abs(clipped_mean) * 1e-6 + 1e-7
            );
            clip_low = max(clip_low, clipped_mean - clipped_threshold);
            clip_high = min(clip_high, clipped_mean + clipped_threshold);
        }
    }

    let flying_on = params.flying_enabled != 0u;
    let flying_threshold = center_luminance + params.flying_sensitivity * robust_scale;
    var sum = vec4<f32>(0.0);
    var kept_count = 0u;
    var flying_removed = 0u;
    var bright_count = 0u;
    var brightest_idx = 0u;
    var brightest_lum = 0.0;
    for (var i = 0u; i < params.num_frames; i++) {
        if (!is_valid(i, pixel_index)) {
            continue;
        }
        let base = i * frame_stride + output_index;
        let color = vec4<f32>(
            frames[base],
            frames[base + 1u],
            frames[base + 2u],
            frames[base + 3u]
        );
        let sample_luminance = luminance(color);
        if (flying_on && sample_luminance > flying_threshold) {
            flying_removed++;
            bright_count++;
            if (sample_luminance > brightest_lum) {
                brightest_lum = sample_luminance;
                brightest_idx = i;
            }
            continue;
        }
        if (!can_clip || (sample_luminance >= clip_low && sample_luminance <= clip_high)) {
            sum += color;
            kept_count++;
        }
    }

    if (flying_on && flying_removed > 0u) {
        flying_mask[pixel_index] = 255u;
        atomicAdd(&flying_counter[0], 1u);
        // Heuristic classification: persistent -> satellite; single-frame
        // elongated -> meteor; single-frame isolated -> ghost.
        var elongated = false;
        let fbase = brightest_idx * frame_stride;
        if (pixel_index >= 1u && pixel_index + 1u < params.tile_pixels) {
            let l = frames[fbase + (pixel_index - 1u) * 4u];
            let r = frames[fbase + (pixel_index + 1u) * 4u];
            if (l > flying_threshold || r > flying_threshold) {
                elongated = true;
            }
        }
        if (bright_count >= 2u) {
            atomicAdd(&flying_counter[2], 1u); // satellite
        } else if (elongated) {
            atomicAdd(&flying_counter[1], 1u); // meteor
        } else {
            atomicAdd(&flying_counter[3], 1u); // ghost
        }
    }
    let all_flying = flying_on && valid_count > 0u && flying_removed == valid_count;
    if (all_flying) {
        output[output_index] = 0.0;
        output[output_index + 1u] = 0.0;
        output[output_index + 2u] = 0.0;
        output[output_index + 3u] = 0.0;
        return;
    }

    let result = select(center, sum / f32(max(kept_count, 1u)), kept_count > 0u);
    output[output_index] = result.r;
    output[output_index + 1u] = result.g;
    output[output_index + 2u] = result.b;
    output[output_index + 3u] = result.a;
}
