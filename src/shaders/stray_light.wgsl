// Nebulb StarTrails AutoStrayLightDetection (inferred semantics).
//
// Suppresses isolated bright outliers (stray light / hot sparks) by comparing
// each pixel to the mean luminance of its neighbourhood (excluding itself).
// A pixel is suppressed toward the neighbourhood mean only when it is much
// brighter (factor) AND the neighbourhood is not near-black (so stars in a dark
// sky are preserved). Opt-in; conservative by design.

struct StrayParams {
    width: u32,
    height: u32,
    factor: f32,
    _pad: f32,
}

@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@group(0) @binding(2) var<uniform> params: StrayParams;

fn lum(r: f32, g: f32, b: f32) -> f32 {
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

@compute @workgroup_size(256, 1, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let n = params.width * params.height;
    let i = gid.x;
    if (i >= n) {
        return;
    }
    let x = i % params.width;
    let y = i / params.width;
    let src = i * 4u;
    let r = input[src];
    let g = input[src + 1u];
    let b = input[src + 2u];
    let a = input[src + 3u];
    let own_lum = lum(r, g, b);

    // Neighbourhood mean luminance over a 5x5 window, excluding the centre.
    var sum = 0.0;
    var count = 0.0;
    for (var dy = -i32(2); dy <= i32(2); dy++) {
        for (var dx = -i32(2); dx <= i32(2); dx++) {
            let nx = i32(x) + dx;
            let ny = i32(y) + dy;
            if (nx < 0 || nx >= i32(params.width) || ny < 0 || ny >= i32(params.height)) {
                continue;
            }
            if (dx == 0 && dy == 0) {
                continue;
            }
            let j = (u32(ny) * params.width + u32(nx)) * 4u;
            sum += lum(input[j], input[j + 1u], input[j + 2u]);
            count += 1.0;
        }
    }
    if (count == 0.0) {
        output[src] = r;
        output[src + 1u] = g;
        output[src + 2u] = b;
        output[src + 3u] = a;
        return;
    }
    let nb_mean = sum / count;

    if (own_lum > nb_mean * params.factor && nb_mean > 0.02) {
        let scale = nb_mean / max(own_lum, 1e-6);
        output[src] = r * scale;
        output[src + 1u] = g * scale;
        output[src + 2u] = b * scale;
        output[src + 3u] = a;
    } else {
        output[src] = r;
        output[src + 1u] = g;
        output[src + 2u] = b;
        output[src + 3u] = a;
    }
}