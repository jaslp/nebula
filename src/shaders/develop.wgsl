struct Params {
    width: u32,
    height: u32,
    black: f32,
    white: f32,
    gamma: f32,
    gain_r: f32,
    gain_g: f32,
    gain_b: f32,
    // Vignetting correction: radial falloff strength (0..1) plus the full-image
    // geometry needed to place each tiled pixel (tiles are linear strips).
    vignette: f32,
    img_width: u32,
    img_height: u32,
    start_pixel: u32,
}

@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> output: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

@compute @workgroup_size(256, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let local = gid.x;
    if (local >= params.width) {
        return;
    }
    let pixel_idx = local * 4u;

    // Absolute position of this tiled pixel within the full image (tiles are
    // linear strips laid over the row-major frame).
    let abs_pixel = params.start_pixel + local;
    let ax = abs_pixel % params.img_width;
    let ay = abs_pixel / params.img_width;
    let cx = f32(params.img_width) * 0.5 - 0.5;
    let cy = f32(params.img_height) * 0.5 - 0.5;
    let nx = (f32(ax) - cx) / max(f32(params.img_width) * 0.5, 1.0);
    let ny = (f32(ay) - cy) / max(f32(params.img_height) * 0.5, 1.0);
    // Normalized radial distance^2: 0 at center, 1 at the corners.
    let r2 = clamp((nx * nx + ny * ny) * 0.5, 0.0, 1.0);
    // Vignette factor (observed attenuation); correct by dividing, floored so
    // corners do not blow up.
    let factor = max(1.0 - params.vignette * r2, 0.3);
    let inv = 1.0 / factor;

    // White-balance gains apply to RGB only; alpha (coverage) is left intact.
    let gains = array<f32, 4>(params.gain_r, params.gain_g, params.gain_b, 1.0);
    for (var c = 0u; c < 4u; c++) {
        var v = input[pixel_idx + c] * gains[c];
        if (c == 3u) {
            output[pixel_idx + c] = v;
            continue;
        }
        // Vignetting correction on the linear signal (optical, before levels).
        v *= inv;
        // Levels stretch: map [black, white] -> [0, 1]
        let range = max(params.white - params.black, 0.0001);
        var out = (v - params.black) / range;
        out = clamp(out, 0.0, 1.0);
        // Gamma correction
        out = pow(out, 1.0 / max(params.gamma, 0.01));
        output[pixel_idx + c] = out;
    }
}