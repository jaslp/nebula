// Trail glow (Nebulb "Resplandor"): halo proporcional a la intensidad de las
// trazas. Paso A: blur horizontal de RGB a un buffer temporal. Paso B: blur
// vertical + suma `input + strength * blur` (el halo escala con la intensidad
// de la traza porque el blur promedia pixeles brillantes). Alfa intacto.

struct Params {
    width: u32,
    height: u32,
    radius: u32,
    strength: f32,
}

@group(0) @binding(0) var<storage, read> input: array<f32>;
@group(0) @binding(1) var<storage, read_write> temp: array<f32>;
@group(0) @binding(2) var<uniform> params: Params;

fn weight(d: i32, radius: i32) -> f32 {
    // Triangular kernel; normalised caller-side by the weight sum.
    return max(1.0 - f32(abs(d)) / f32(radius + 1), 0.0);
}

@compute @workgroup_size(256, 1)
fn blur_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    let local = gid.x;
    if (local >= params.width * params.height) {
        return;
    }
    let x = i32(local % params.width);
    let y = local / params.width;
    var sum = array<f32, 3>(0.0, 0.0, 0.0);
    var wsum = 0.0;
    for (var d = -i32(params.radius); d <= i32(params.radius); d++) {
        let sx = clamp(x + d, 0, i32(params.width) - 1);
        let w = weight(d, i32(params.radius));
        let base = (u32(y) * params.width + u32(sx)) * 4u;
        for (var c = 0u; c < 3u; c++) {
            sum[c] += input[base + c] * w;
        }
        wsum += w;
    }
    let base = local * 4u;
    for (var c = 0u; c < 3u; c++) {
        temp[base + c] = sum[c] / max(wsum, 1e-4);
    }
    temp[base + 3u] = input[base + 3u];
}

@group(0) @binding(3) var<storage, read_write> output: array<f32>;

@compute @workgroup_size(256, 1)
fn blur_v_add(@builtin(global_invocation_id) gid: vec3<u32>) {
    let local = gid.x;
    if (local >= params.width * params.height) {
        return;
    }
    let x = local % params.width;
    let y = local / params.width;
    var sum = array<f32, 3>(0.0, 0.0, 0.0);
    var wsum = 0.0;
    for (var d = -i32(params.radius); d <= i32(params.radius); d++) {
        let sy = clamp(i32(y) + d, 0, i32(params.height) - 1);
        let w = weight(d, i32(params.radius));
        let base = (u32(sy) * params.width + x) * 4u;
        for (var c = 0u; c < 3u; c++) {
            sum[c] += temp[base + c] * w;
        }
        wsum += w;
    }
    let base = local * 4u;
    for (var c = 0u; c < 3u; c++) {
        let glow = sum[c] / max(wsum, 1e-4);
        let v = input[base + c] + params.strength * glow;
        output[base + c] = clamp(v, 0.0, 1.0);
    }
    output[base + 3u] = input[base + 3u];
}