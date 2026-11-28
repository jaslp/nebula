struct Params {
    width: u32,
    height: u32,
    black: f32,
    white: f32,
    gamma: f32,
}

@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= params.width || y >= params.height) {
        return;
    }
    let pixel_idx = (y * params.width + x) * 4u;

    for (var c = 0u; c < 4u; c++) {
        let v = input[pixel_idx + c];
        // Levels stretch: map [black, white] -> [0, 1]
        let range = max(params.white - params.black, 0.0001);
        var out = (v - params.black) / range;
        out = clamp(out, 0.0, 1.0);
        // Gamma correction
        out = pow(out, 1.0 / max(params.gamma, 0.01));
        output[pixel_idx + c] = out;
    }
}
