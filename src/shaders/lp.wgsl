// Light-pollution reduction pass (Nebulb-style adaptive surface, GPU).
//
// Stages (params.stage):
//   0 = blocks: per-block mean luminance over the band (alpha>0 = valid).
//   1 = blur_h: horizontal blur of the block grid -> temp.
//   2 = blur_v: vertical blur of temp -> surface.
//   3 = apply: subtract the smoothed surface * reduction_k from band RGB; alpha intact.
//
// The block grid is small (width/16 x height/16), so the blur runs over the whole
// grid once; the heavy pixel work is banded like develop to respect buffer limits.

struct LpParams {
    width: u32,
    height: u32,
    block_size: u32,
    grid_w: u32,
    grid_h: u32,
    reduction_k: f32,
    blur_radius: u32,
    stage: u32,
    band_row0: u32,
    band_rows: u32,
    uniformity: f32,
    uniform_lum: f32,
    gain_factor: f32,
}

@group(0) @binding(0) var<storage, read> frames: array<f32>;
@group(0) @binding(1) var<storage, read_write> blocks: array<f32>;
@group(0) @binding(2) var<storage, read_write> temp: array<f32>;
@group(0) @binding(3) var<storage, read_write> surface: array<f32>;
@group(0) @binding(4) var<uniform> params: LpParams;
@group(0) @binding(5) var<storage, read_write> output: array<f32>;
@group(0) @binding(6) var<storage, read> mask: array<f32>;

fn luminance(color: vec4<f32>) -> f32 {
    return 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
}

fn clamp_index(v: i32, hi: i32) -> i32 {
    return clamp(v, 0, hi);
}

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let stage = params.stage;

    if (stage == 0u) {
        // One invocation per block in the current band; per-channel mean RGB.
        let index = gid.x;
        let band_blocks = (params.band_rows / params.block_size) * params.grid_w;
        if (index >= band_blocks) {
            return;
        }
        let bx = i32(index % params.grid_w);
        let by = i32(params.band_row0 / params.block_size) + i32(index / params.grid_w);
        let x0 = bx * i32(params.block_size);
        let y0 = by * i32(params.block_size);
        let x1 = min(x0 + i32(params.block_size), i32(params.width));
        let y1 = min(y0 + i32(params.block_size), i32(params.height));
        var sum_r = 0.0;
        var sum_g = 0.0;
        var sum_b = 0.0;
        var count = 0.0;
        for (var y = y0; y < y1; y++) {
            for (var x = x0; x < x1; x++) {
                let idx = ((u32(y) - params.band_row0) * params.width + u32(x)) * 4u;
                let alpha = frames[idx + 3u];
                if (alpha <= 0.0) {
                    continue;
                }
                sum_r += frames[idx];
                sum_g += frames[idx + 1u];
                sum_b += frames[idx + 2u];
                count += 1.0;
            }
        }
        let bi = 3u * (u32(by) * params.grid_w + u32(bx));
        let inv = select(0.0, 1.0 / count, count > 0.0);
        blocks[bi] = sum_r * inv;
        blocks[bi + 1u] = sum_g * inv;
        blocks[bi + 2u] = sum_b * inv;
        return;
    }

    if (stage == 1u || stage == 2u) {
        // Separable blur over the block grid, per channel (3 floats per block).
        let index = gid.x;
        let total = params.grid_w * params.grid_h;
        if (index >= total) {
            return;
        }
        let x = i32(index % params.grid_w);
        let y = i32(index / params.grid_w);
        let r = i32(params.blur_radius);
        var sr = 0.0;
        var sg = 0.0;
        var sb = 0.0;
        var weight = 0.0;
        if (stage == 1u) {
            for (var dx = -r; dx <= r; dx++) {
                let sx = clamp_index(x + dx, i32(params.grid_w) - 1);
                let w = f32(r + 1 - abs(dx));
                let b = 3u * (u32(y) * params.grid_w + u32(sx));
                sr += blocks[b] * w;
                sg += blocks[b + 1u] * w;
                sb += blocks[b + 2u] * w;
                weight += w;
            }
        } else {
            for (var dy = -r; dy <= r; dy++) {
                let sy = clamp_index(y + dy, i32(params.grid_h) - 1);
                let w = f32(r + 1 - abs(dy));
                let b = 3u * (u32(sy) * params.grid_w + u32(x));
                sr += temp[b] * w;
                sg += temp[b + 1u] * w;
                sb += temp[b + 2u] * w;
                weight += w;
            }
        }
        let o = 3u * (u32(y) * params.grid_w + u32(x));
        if (stage == 1u) {
            temp[o] = sr / weight;
            temp[o + 1u] = sg / weight;
            temp[o + 2u] = sb / weight;
        } else {
            surface[o] = sr / weight;
            surface[o + 1u] = sg / weight;
            surface[o + 2u] = sb / weight;
        }
        return;
    }

    if (stage == 3u) {
        // Apply over band pixels: bilinear sample of the smoothed per-channel surface.
        let index = gid.x;
        let band_pixels = params.band_rows * params.width;
        if (index >= band_pixels) {
            return;
        }
        let local_x = index % params.width;
        let local_y = index / params.width;
        let px = f32(local_x);
        let py = f32(params.band_row0 + local_y);
        let bs = f32(params.block_size);
        let cf_x = px / bs - 0.5;
        let cf_y = py / bs - 0.5;
        let x0 = i32(floor(cf_x));
        let y0 = i32(floor(cf_y));
        let tx = cf_x - f32(x0);
        let ty = cf_y - f32(y0);
        let x0c = clamp_index(x0, i32(params.grid_w) - 1);
        let x1c = clamp_index(x0 + 1, i32(params.grid_w) - 1);
        let y0c = clamp_index(y0, i32(params.grid_h) - 1);
        let y1c = clamp_index(y0 + 1, i32(params.grid_h) - 1);
        let gw = i32(params.grid_w);
        let b00 = 3u * (u32(y0c) * u32(gw) + u32(x0c));
        let b10 = 3u * (u32(y0c) * u32(gw) + u32(x1c));
        let b01 = 3u * (u32(y1c) * u32(gw) + u32(x0c));
        let b11 = 3u * (u32(y1c) * u32(gw) + u32(x1c));
        // Per-channel bilinear interpolation of the LP surface.
        var s_r = mix(mix(surface[b00], surface[b10], tx), mix(surface[b01], surface[b11], tx), ty);
        var s_g = mix(mix(surface[b00 + 1u], surface[b10 + 1u], tx), mix(surface[b01 + 1u], surface[b11 + 1u], tx), ty);
        var s_b = mix(mix(surface[b00 + 2u], surface[b10 + 2u], tx), mix(surface[b01 + 2u], surface[b11 + 2u], tx), ty);
        let pix = (params.band_row0 + local_y) * params.width + local_x;
        let m = mask[pix];
        // frames/output are band-sized buffers, so index them locally; the mask
        // is full-frame, so index it absolutely.
        let src = (local_y * params.width + local_x) * 4u;
        let k = params.reduction_k;
        let gf = params.gain_factor;
        // Per-channel subtraction of the LP surface, gated by the sky mask.
        // Per-channel (not luminance) avoids crushing low channels (e.g. red in a
        // blue sky) and preserves stars, which sit well above the local surface.
        var v0 = (frames[src] - s_r * k * m) * (1.0 + (gf - 1.0) * m);
        var v1 = (frames[src + 1] - s_g * k * m) * (1.0 + (gf - 1.0) * m);
        var v2 = (frames[src + 2] - s_b * k * m) * (1.0 + (gf - 1.0) * m);
        // Uniformity lifts sky luminance toward the sky mean (brightens dark zones).
        let lum = 0.2126 * v0 + 0.7152 * v1 + 0.0722 * v2;
        if (lum > 1e-4) {
            let scale = 1.0 + (params.uniform_lum / lum - 1.0) * params.uniformity * m;
            v0 *= scale;
            v1 *= scale;
            v2 *= scale;
        }
        output[src] = max(v0, 0.0);
        output[src + 1] = max(v1, 0.0);
        output[src + 2] = max(v2, 0.0);
        output[src + 3u] = frames[src + 3u];
        return;
    }
}