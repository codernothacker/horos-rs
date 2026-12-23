// reslice.rs adds the textures and `interpolate`, which picks one of them.

struct Params {
    // Voxel coordinates: origin + column * dcol + row * drow + k * dslab.
    origin: vec4f,
    dcol: vec4f,
    drow: vec4f,
    dslab: vec4f,
    dims: vec3i,
    // Samples used: `first`, `first + every` and so on, `count` in all.
    count: i32,
    // Bricks per axis, and voxels from one to the next; see volume.rs.
    grid: vec3i,
    first: i32,
    step: vec3i,
    every: i32,
    outside: f32,
    mode: u32,
    pad: vec2u,
}

const MEAN: u32 = 0u;
const MAX: u32 = 1u;

@group(0) @binding(0) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

fn trilinear(t: texture_3d<f32>, a: vec3i, b: vec3i, f: vec3f) -> f32 {
    let y0z0 = mix(textureLoad(t, a, 0).r, textureLoad(t, vec3i(b.x, a.y, a.z), 0).r, f.x);
    let y1z0 = mix(textureLoad(t, vec3i(a.x, b.y, a.z), 0).r, textureLoad(t, vec3i(b.x, b.y, a.z), 0).r, f.x);
    let y0z1 = mix(textureLoad(t, vec3i(a.x, a.y, b.z), 0).r, textureLoad(t, vec3i(b.x, a.y, b.z), 0).r, f.x);
    let y1z1 = mix(textureLoad(t, vec3i(a.x, b.y, b.z), 0).r, textureLoad(t, b, 0).r, f.x);
    return mix(mix(y0z0, y1z0, f.y), mix(y0z1, y1z1, f.y), f.z);
}

fn inside(v: vec3f) -> bool {
    return all(v >= vec3f(-0.5)) && all(v <= vec3f(params.dims) - 0.5);
}

fn sample_volume(v: vec3f) -> f32 {
    let lo = floor(v);
    let i = vec3i(lo);
    let last = params.dims - 1;
    return interpolate(clamp(i, vec3i(0), last), clamp(i + 1, vec3i(0), last), v - lo);
}

// The part of the samples, from .x to before .y, that can be inside the volume. A little too
// long, so that rounding never loses one; `inside` has the last word.
fn clip(start: vec3f) -> vec2i {
    let none = vec2i(0);
    let count = f32(params.count);
    let from_first = start + f32(params.first) * params.dslab.xyz;
    let move_by = f32(params.every) * params.dslab.xyz;
    let margin = 0.02 + 1e-6 * abs(from_first);
    let low = -0.5 - margin - from_first;
    let high = vec3f(params.dims) - 0.5 + margin - from_first;
    var near = 0.0;
    var far = count;
    for (var i = 0; i < 3; i++) {
        if abs(move_by[i]) * count < 1e-3 {
            if low[i] > 0.0 || high[i] < 0.0 {
                return none;
            }
            continue;
        }
        let a = low[i] / move_by[i];
        let b = high[i] / move_by[i];
        near = max(near, min(a, b));
        far = min(far, max(a, b));
    }
    if near > far {
        return none;
    }
    return vec2i(i32(floor(near)), min(i32(floor(far)) + 1, params.count));
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let p = position.xy - 0.5;
    let start = params.origin.xyz + p.x * params.dcol.xyz + p.y * params.drow.xyz;
    var acc = 0.0;
    var count = 0.0;
    let part = clip(start);
    for (var j = part.x; j < part.y; j++) {
        let v = start + f32(params.first + j * params.every) * params.dslab.xyz;
        if !inside(v) {
            continue;
        }
        let x = sample_volume(v);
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
