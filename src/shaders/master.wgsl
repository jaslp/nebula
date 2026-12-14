// Master-image fusion (Nebulb "imagen maestra"): the master frame (well-lit
// foreground, shot separately) replaces the sky stack below the horizon, with
// a feathered transition. Analytic mask from horizon fraction + feather band;
// no mask buffer needed. Alpha taken from the stack.

struct Params {
    width: u32,
    height: u32,
    horizon: f32,
    feather: f32,
}

@group(0) @binding(0) var<storage, read> stack: array<f32>;
@group(0) @binding(1) var<storage, read> master: array<f32>;
@group(0) @binding(2) var<storage, read_write> output: array<f32>;
@group(0) @binding(3) var<uniform> params: Params;

@compute @workgroup_size(256, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let local = gid.x;
    if (local >= params.width * params.height) {
        return;
    }
    let x = local % params.width;
    let y = local / params.width;
    // Ground weight: 1 below horizon, 0 above, smoothstep across the feather.
    let horizon_y = params.horizon * f32(params.height);
    let half = max(params.feather * f32(params.height) * 0.5, 0.5);
    let t = clamp((f32(y) - (horizon_y - half)) / (2.0 * half), 0.0, 1.0);
    let m = t * t * (3.0 - 2.0 * t);
    let base = local * 4u;
    for (var c = 0u; c < 3u; c++) {
        output[base + c] = clamp(
            stack[base + c] * (1.0 - m) + master[base + c] * m,
            0.0,
            1.0,
        );
    }
    output[base + 3u] = stack[base + 3u];
}