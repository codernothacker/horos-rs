struct Params {
    // Voxel coordinates: origin + column * dcol + row * drow + k * dslab.
    origin: vec4f,
    dcol: vec4f,
    drow: vec4f,
    dslab: vec4f,
    dims: vec3i,
    samples: i32,
    outside: f32,
    mode: u32,
    pad: vec2u,
}

const MEAN: u32 = 0u;
const MAX: u32 = 1u;

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var volume: texture_3d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

fn voxel(at: vec3i) -> f32 {
    return textureLoad(volume, clamp(at, vec3i(0), params.dims - 1), 0).r;
}

fn trilinear(v: vec3f) -> f32 {
    let lo = floor(v);
    let f = v - lo;
    let i = vec3i(lo);
    let y0z0 = mix(voxel(i), voxel(i + vec3i(1, 0, 0)), f.x);
    let y1z0 = mix(voxel(i + vec3i(0, 1, 0)), voxel(i + vec3i(1, 1, 0)), f.x);
    let y0z1 = mix(voxel(i + vec3i(0, 0, 1)), voxel(i + vec3i(1, 0, 1)), f.x);
    let y1z1 = mix(voxel(i + vec3i(0, 1, 1)), voxel(i + vec3i(1, 1, 1)), f.x);
    return mix(mix(y0z0, y1z0, f.y), mix(y0z1, y1z1, f.y), f.z);
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = position.xy - 0.5;
    let start = params.origin.xyz + p.x * params.dcol.xyz + p.y * params.drow.xyz;
    var acc = 0.0;
    var count = 0.0;
    for (var k = 0; k < params.samples; k++) {
        let v = start + f32(k) * params.dslab.xyz;
        if any(v < vec3f(-0.5)) || any(v > vec3f(params.dims) - 0.5) {
            continue;
        }
        let x = trilinear(v);
        if count == 0.0 {
            acc = x;
        } else if params.mode == MEAN {
            acc += x;
        } else if params.mode == MAX {
            acc = max(acc, x);
        } else {
            acc = min(acc, x);
        }
        count += 1.0;
    }
    if count == 0.0 {
        return vec4f(params.outside, 0.0, 0.0, 1.0);
    }
    if params.mode == MEAN {
        acc /= count;
    }
    return vec4f(acc, 0.0, 0.0, 1.0);
}
