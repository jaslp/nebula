struct Params {
    width: u32,
    height: u32,
    num_frames: u32,
    sigma: f32,
}

@group(0) @binding(0) var<storage, read> frames: array<f32>;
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
    let n = params.num_frames;
    let frame_stride = params.width * params.height * 4u;

    // Pass 1: mean and variance across frames
    var mean = vec4<f32>(0.0);
    for (var i = 0u; i < n; i++) {
        let base = i * frame_stride + pixel_idx;
        mean += vec4<f32>(frames[base], frames[base + 1u], frames[base + 2u], frames[base + 3u]);
    }
    mean /= f32(n);

    var variance = vec4<f32>(0.0);
    for (var i = 0u; i < n; i++) {
        let base = i * frame_stride + pixel_idx;
        let v = vec4<f32>(frames[base], frames[base + 1u], frames[base + 2u], frames[base + 3u]);
        let d = v - mean;
        variance += d * d;
    }
    variance /= f32(n);
    let std = sqrt(variance);

    // Pass 2: sigma-clipped mean
    var sum = vec4<f32>(0.0);
    var count = 0u;
    for (var i = 0u; i < n; i++) {
        let base = i * frame_stride + pixel_idx;
        let v = vec4<f32>(frames[base], frames[base + 1u], frames[base + 2u], frames[base + 3u]);
        let d = abs(v - mean);
        let keep = d <= params.sigma * std;
        if (keep.r && keep.g && keep.b && keep.a) {
            sum += v;
            count++;
        }
    }

    if (count == 0u) {
        output[pixel_idx] = mean.r;
        output[pixel_idx + 1u] = mean.g;
        output[pixel_idx + 2u] = mean.b;
        output[pixel_idx + 3u] = mean.a;
    } else {
        output[pixel_idx] = sum.r / f32(count);
        output[pixel_idx + 1u] = sum.g / f32(count);
        output[pixel_idx + 2u] = sum.b / f32(count);
        output[pixel_idx + 3u] = sum.a / f32(count);
    }
}
