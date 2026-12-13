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
        // One invocation per block in the current band.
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
        var sum = 0.0;
        var count = 0.0;
        for (var y = y0; y < y1; y++) {
            for (var x = x0; x < x1; x++) {
                let idx = (u32(y) * params.width + u32(x)) * 4u;
                let alpha = frames[idx + 3u];
                if (alpha <= 0.0) {
                    continue;
                }
                let color = vec4<f32>(frames[idx], frames[idx + 1u], frames[idx + 2u], alpha);
                sum += luminance(color);
                count += 1.0;
            }
        }
        blocks[by * i32(params.grid_w) + bx] = select(0.0, sum / count, count > 0.0);
        return;
    }

    if (stage == 1u || stage == 2u) {
        // Separable blur over the block grid.
        let index = gid.x;
        let total = params.grid_w * params.grid_h;
        if (index >= total) {
            return;
        }
        let x = i32(index % params.grid_w);
        let y = i32(index / params.grid_w);
        let r = i32(params.blur_radius);
        var sum = 0.0;
        var weight = 0.0;
        if (stage == 1u) {
            for (var dx = -r; dx <= r; dx++) {
                let sx = clamp_index(x + dx, i32(params.grid_w) - 1);
                let w = f32(r + 1 - abs(dx));
                sum += blocks[y * i32(params.grid_w) + sx] * w;
                weight += w;
            }
        } else {
            for (var dy = -r; dy <= r; dy++) {
                let sy = clamp_index(y + dy, i32(params.grid_h) - 1);
                let w = f32(r + 1 - abs(dy));
                sum += temp[sy * i32(params.grid_w) + x] * w;
                weight += w;
            }
        }
        let out = sum / weight;
        if (stage == 1u) {
            temp[y * i32(params.grid_w) + x] = out;
        } else {
            surface[y * i32(params.grid_w) + x] = out;
        }
        return;
    }

    if (stage == 3u) {
        // Apply over band pixels: bilinear sample of the smoothed surface.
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
        let s00 = surface[y0c * gw + x0c];
        let s10 = surface[y0c * gw + x1c];
        let s01 = surface[y1c * gw + x0c];
        let s11 = surface[y1c * gw + x1c];
        let s_raw = mix(mix(s00, s10, tx), mix(s01, s11, tx), ty);
        let pix = params.band_row0 * params.width + local_x;
        let m = mask[pix];
        let src = pix * 4u;
        let k = params.reduction_k;
        let gf = params.gain_factor;
        // Reduction + gain, gated by the sky mask (LP applies to sky, not ground).
        var v0 = (frames[src] - s_raw * k * m) * (1.0 + (gf - 1.0) * m);
        var v1 = (frames[src + 1] - s_raw * k * m) * (1.0 + (gf - 1.0) * m);
        var v2 = (frames[src + 2] - s_raw * k * m) * (1.0 + (gf - 1.0) * m);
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