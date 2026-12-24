// reslice.rs adds the textures, `interpolate`, which picks one of them, and `fs_main`.

struct Params {
    // Voxel coordinates: origin + column * dcol + row * drow, on the first face for even
    // samples and in the middle for those on slices, and dslab for one unit through the slab.
    origin: vec4f,
    dcol: vec4f,
    drow: vec4f,
    dslab: vec4f,
    dims: vec3i,
    // Samples through the slab. With an `axis` at most, and it depends on the pixel.
    count: i32,
    // Bricks per axis, and voxels from one to the next; see volume.rs.
    grid: vec3i,
    // That of the slices with samples on them, or -1.
    axis: i32,
    step: vec3i,
    // A draft uses one sample of so many.
    every: i32,
    outside: f32,
    mode: u32,
    // Of the thickness, in slices.
    half: f32,
    pad: u32,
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

// The samples of a pixel, as `SlabLine` in viewer_types has them.
struct Line {
    low: f32,
    high: f32,
    below: f32,
    count: i32,
}

fn place(line: Line, k: i32) -> f32 {
    if k <= 0 {
        return line.low;
    }
    if k >= line.count - 1 {
        return line.high;
    }
    return line.below + f32(k);
}

fn weight(line: Line, k: i32) -> f32 {
    return (place(line, k + 1) - place(line, k - 1)) * 0.5;
}

// The part of the samples, from .x to before .y, that can be inside the volume. A little too
// long, so that rounding never loses one; `inside` has the last word. For even
// samples.
fn clip(start: vec3f, first: i32, used: i32) -> vec2i {
    let none = vec2i(0);
    let count = f32(used);
    let from_first = start + f32(first) * params.dslab.xyz;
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
    return vec2i(i32(floor(near)), min(i32(floor(far)) + 1, used));
}

fn reslice(p: vec2f) -> vec4f {
    var start = params.origin.xyz + p.x * params.dcol.xyz + p.y * params.drow.xyz;
    var line = Line(0.0, f32(params.count - 1), 0.0, params.count);
    if params.axis >= 0 {
        let middle = start[params.axis];
        // Exactly 0 on the axis, so that the samples lie exactly on the slices.
        start -= middle * params.dslab.xyz;
        line.low = max(middle - params.half, -0.5);
        line.high = min(middle + params.half, f32(params.dims[params.axis]) - 0.5);
        if line.low > line.high {
            return vec4f(params.outside, 0.0, 0.0, 1.0);
        }
        line.below = floor(line.low);
        line.count = max(i32(ceil(line.high) - 1.0 - line.below), 0) + 2;
    }
    let first = (line.count - 1) % params.every / 2;
    let used = (line.count - 1 - first) / params.every + 1;
    var part = vec2i(0, used);
    if params.axis < 0 {
        part = clip(start, first, used);
    }
    var some = false;
    var acc = 0.0;
    var total = 0.0;
    for (var j = part.x; j < part.y; j++) {
        let k = first + j * params.every;
        let v = start + place(line, k) * params.dslab.xyz;
        if !inside(v) {
            continue;
        }
        let x = sample_volume(v);
        if params.mode == MEAN {
            let w = weight(line, k);
            // A running mean stays exact where all values are equal, and has no part without
            // a length.
            total += w;
            if !some || total <= 0.0 {
                acc = x;
            } else {
                acc += (x - acc) * (w / total);
            }
        } else if !some {
            acc = x;
        } else if params.mode == MAX {
            acc = max(acc, x);
        } else {
            acc = min(acc, x);
        }
        some = true;
    }
    if !some {
        return vec4f(params.outside, 0.0, 0.0, 1.0);
    }
    return vec4f(acc, 0.0, 0.0, 1.0);
}
