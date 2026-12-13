// Star-trail gap fill (Nebulb FillGaps/GapSize, inferred semantics).
//
// Fills pixels rejected as flying objects (mask >= 200) by averaging the bright
// non-rejected neighbors within `gap_size` pixels. Non-rejected pixels are copied
// unchanged. No shared memory: neighbors are read from global buffers (gap capped
// at 8), avoiding workgroup-storage limits.

struct FillParams {
    width: u32,
    height: u32,
    gap_size: u32,
    _pad: u32,
}

@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read> mask: array<u32>;
@group(0) @binding(2) var<storage, read_write> output: array<f32>;
@group(0) @binding(3) var<uniform> params: FillParams;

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
    let gap = min(params.gap_size, 8u);
    let src = i * 4u;
    let own_r = input[src];
    let own_g = input[src + 1u];
    let own_b = input[src + 2u];
    let own_a = input[src + 3u];

    if (mask[i] < 200u) {
        output[src] = own_r;
        output[src + 1u] = own_g;
        output[src + 2u] = own_b;
        output[src + 3u] = own_a;
        return;
    }

    let x = i % params.width;
    let y = i / params.width;
    var sum_r = 0.0;
    var sum_g = 0.0;
    var sum_b = 0.0;
    var count = 0.0;
    for (var dy = -i32(gap); dy <= i32(gap); dy++) {
        for (var dx = -i32(gap); dx <= i32(gap); dx++) {
            let nx = i32(x) + dx;
            let ny = i32(y) + dy;
            if (nx < 0 || nx >= i32(params.width) || ny < 0 || ny >= i32(params.height)) {
                continue;
            }
            let j = u32(ny) * params.width + u32(nx);
            if (mask[j] >= 200u) {
                continue;
            }
            let js = j * 4u;
            let r = input[js];
            let g = input[js + 1u];
            let b = input[js + 2u];
            if (lum(r, g, b) > 0.3) {
                sum_r += r;
                sum_g += g;
                sum_b += b;
                count += 1.0;
            }
        }
    }
    if (count > 0.0) {
        output[src] = sum_r / count;
        output[src + 1u] = sum_g / count;
        output[src + 2u] = sum_b / count;
        output[src + 3u] = own_a;
    } else {
        output[src] = own_r;
        output[src + 1u] = own_g;
        output[src + 2u] = own_b;
        output[src + 3u] = own_a;
    }
}