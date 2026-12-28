// raycast.rs adds the textures of the volume, `seen`, `interpolate`, `slope_at`, `hidden` and
// `fs_main`, which calls one of `project`, `render` and `pick`.

struct Params {
    // Voxel coordinates of a pixel's ray at 0 mm: origin + column * origin_col + row * origin_row.
    origin: vec4f,
    origin_col: vec4f,
    origin_row: vec4f,
    // Its direction in patient space, of any length.
    ray: vec4f,
    ray_col: vec4f,
    ray_row: vec4f,
    // Rows of the matrix from patient directions to voxels; also from a gradient per voxel
    // to one per mm, when it multiplies from the left.
    inverse: array<vec4f, 3>,
    // From voxels to the crop box, which reaches from -1 to 1.
    crop: array<vec4f, 3>,
    dims: vec3i,
    max_count: i32,
    // Bricks per axis, and voxels from one to the next; see volume.rs.
    grid: vec3i,
    // Samples taken in place of one.
    refine: i32,
    step: vec3i,
    mode: u32,
    // Ambient, diffuse, specular, power.
    light: vec4f,
    background: vec3f,
    // 0 is without light, and 2 with less exact light in what is faint.
    shaded: u32,
    // The longest distance between samples, in mm.
    gap: f32,
    // No sample is before this many mm.
    near: f32,
    outside: f32,
    // The opacity that `pick` looks for.
    threshold: f32,
    // The value of the first entry of the table, and entries per value.
    first: f32,
    scale: f32,
    // The slope per mm from which on material counts as a surface.
    steep: f32,
    // Not 0 while the speed is measured: the mask must not save any work.
    unmasked: u32,
    // Blocks of the volume per axis, and the voxels of one as a power of two; see blocks.rs.
    blocks: vec3i,
    block_shift: u32,
}

const MEAN: u32 = 0u;
const MAX: u32 = 1u;
const MIN: u32 = 2u;
const TABLE_LAST: i32 = 1023;
// The opacity of 1 mm of a veil, and how many samples of it have one light in a draft.
const FAINT: f32 = 0.02;
const FAINT_STEP: i32 = 8;
const LARGEST: f32 = 3.4e38;

@group(0) @binding(0) var<uniform> params: Params;
// Colour, and the opacity of 1 mm.
@group(0) @binding(1) var<uniform> transfer: array<vec4f, 1024>;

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

fn sample_volume(v: vec3f) -> f32 {
    let lo = floor(v);
    let i = vec3i(lo);
    let last = params.dims - 1;
    return interpolate(clamp(i, vec3i(0), last), clamp(i + 1, vec3i(0), last), v - lo);
}

struct Ray {
    // In voxels, and voxels per mm.
    start: vec3f,
    move_by: vec3f,
    // Unit vector in patient space.
    direction: vec3f,
    // In mm: where the ray enters, and between samples.
    enter: f32,
    gap: f32,
    // 0 when it misses.
    count: i32,
}

// The part of the range that is between `low` and `high` on every axis.
fn clip(start: vec3f, move_by: vec3f, low: vec3f, high: vec3f, range: vec2f) -> vec2f {
    var part = range;
    for (var i = 0; i < 3; i++) {
        if abs(move_by[i]) < 1e-7 {
            if start[i] < low[i] || start[i] > high[i] {
                return vec2f(1.0, 0.0);
            }
            continue;
        }
        let a = (low[i] - start[i]) / move_by[i];
        let b = (high[i] - start[i]) / move_by[i];
        part = vec2f(max(part.x, min(a, b)), min(part.y, max(a, b)));
    }
    return part;
}

// Every ray is cut into equal parts, no longer than `gap`, with a sample in the middle of
// each. So neither the opacity nor the mean of an even material depends on `gap`.
fn ray_of(p: vec2f) -> Ray {
    var ray: Ray;
    ray.start = params.origin.xyz + p.x * params.origin_col.xyz + p.y * params.origin_row.xyz;
    ray.direction = normalize(params.ray.xyz + p.x * params.ray_col.xyz + p.y * params.ray_row.xyz);
    ray.move_by = vec3f(
        dot(params.inverse[0].xyz, ray.direction),
        dot(params.inverse[1].xyz, ray.direction),
        dot(params.inverse[2].xyz, ray.direction),
    );
    var part = vec2f(params.near, 1e9);
    part = clip(ray.start, ray.move_by, vec3f(-0.5), vec3f(params.dims) - 0.5, part);
    let at = vec4f(ray.start, 1.0);
    let to = vec4f(ray.move_by, 0.0);
    part = clip(
        vec3f(dot(params.crop[0], at), dot(params.crop[1], at), dot(params.crop[2], at)),
        vec3f(dot(params.crop[0], to), dot(params.crop[1], to), dot(params.crop[2], to)),
        vec3f(-1.0),
        vec3f(1.0),
        part,
    );
    let length = part.y - part.x;
    ray.enter = part.x;
    ray.gap = 0.0;
    ray.count = 0;
    if length > 0.0 {
        // The subtraction keeps rounding from adding a sample.
        let count = clamp(i32(ceil(length / params.gap - 1e-3)), 1, params.max_count);
        ray.count = count * params.refine;
        ray.gap = length / f32(ray.count);
    }
    return ray;
}

fn distance_of(ray: Ray, j: i32) -> f32 {
    return ray.enter + (f32(j) + 0.5) * ray.gap;
}

fn block_of(v: vec3f) -> vec3i {
    return clamp(vec3i(floor(v)), vec3i(0), params.dims - 1) >> vec3u(params.block_shift);
}

// Whether a sample here can show anything of the volume.
fn is_seen(block: vec3i) -> bool {
    let n = u32(block.x + params.blocks.x * (block.y + params.blocks.y * block.z));
    return ((seen[n >> 7u][(n >> 5u) & 3u] >> (n & 31u)) & 1u) == 1u;
}

// The first sample after `j` that can be in another block.
fn after_block(ray: Ray, j: i32, block: vec3i) -> i32 {
    // To where the ray leaves the block, less a hundredth of a voxel, whatever is rounded. A
    // block at the end of the volume has no wall there.
    let side = f32(1u << params.block_shift);
    let ahead = ray.move_by > vec3f(0.0);
    // Not with `select`: OpenGL has none between truths.
    let more = (ahead & (block + 1 < params.blocks)) | (!ahead & (block > vec3i(0)));
    let has_wall = more & (abs(ray.move_by) > vec3f(1e-7));
    let wall = select(vec3f(block) * side + 0.01, vec3f(block + 1) * side - 0.01, ahead);
    let speed = select(vec3f(1.0), ray.move_by, has_wall);
    let walls = select(vec3f(1e9), (wall - ray.start) / speed, has_wall);
    let leaves = min(walls.x, min(walls.y, walls.z));
    let samples = ceil((leaves - ray.enter) / ray.gap - 0.5);
    return max(j + 1, i32(min(samples, f32(ray.count))));
}

// For a maximum or minimum `seen` has 256 numbers, and then for each block the place of one: no
// sample in it is larger, or for a minimum none of the negative values.
fn bound_of(block: vec3i) -> f32 {
    let n = u32(block.x + params.blocks.x * (block.y + params.blocks.y * block.z));
    let place = (seen[64u + (n >> 4u)][(n >> 2u) & 3u] >> (8u * (n & 3u))) & 255u;
    return bitcast<f32>(seen[place >> 2u][place & 3u]);
}

fn classify(x: f32) -> vec4f {
    let at = clamp((x - params.first) * params.scale, 0.0, f32(TABLE_LAST));
    let i = i32(at);
    return mix(transfer[i], transfer[min(i + 1, TABLE_LAST)], at - f32(i));
}

// Opacity over the length of one sample, from that of 1 mm.
fn over(opacity: f32, gap: f32) -> f32 {
    if opacity >= 1.0 {
        return 1.0;
    }
    return 1.0 - exp(gap * log(1.0 - opacity));
}

fn per_mm(slope: vec3f) -> vec3f {
    let rows = params.inverse;
    return slope.x * rows[0].xyz + slope.y * rows[1].xyz + slope.z * rows[2].xyz;
}

// A light at the viewer, on both sides of a surface: how much the surface faces it, and how much
// of a surface there is.
fn light_at(v: vec3f, direction: vec3f) -> vec2f {
    let slope = per_mm(slope_at(v));
    let size = length(slope);
    if size == 0.0 {
        return vec2f(0.0);
    }
    let facing = min(abs(dot(slope / size, direction)), 1.0);
    // Even material has no surface, only rounding errors in any direction.
    return vec2f(facing, min(size / params.steep, 1.0));
}

fn lit_by(color: vec3f, light: vec2f) -> vec3f {
    let shine = params.light.z * exp(params.light.w * log(max(light.x, 1e-6)));
    let lit = min(color * (params.light.x + params.light.y * light.x) + shine, vec3f(1.0));
    return mix(color, lit, light.y);
}

fn shade(color: vec3f, v: vec3f, direction: vec3f) -> vec3f {
    return lit_by(color, light_at(v, direction));
}

// The largest value of a ray, or its mean, or for a minimum the largest of the negative values:
// that is the same with fewer signs. The block that can have the largest goes first. After it
// most of the others can have nothing larger and are left out.
fn project(p: vec2f) -> vec4f {
    let ray = ray_of(p);
    let is_mean = params.mode == MEAN;
    let sign = select(1.0, -1.0, params.mode == MIN);
    var first = vec2i(0);
    if !is_mean {
        var highest = -LARGEST;
        var at = 0;
        while at < ray.count {
            let block = block_of(ray.start + distance_of(ray, at) * ray.move_by);
            let after = after_block(ray, at, block);
            let bound = bound_of(block);
            if bound > highest {
                highest = bound;
                first = vec2i(at, after);
            }
            at = after;
        }
    }
    var acc = select(-LARGEST, 0.0, is_mean);
    var count = 0.0;
    // The samples of that block, and then all from the beginning. One loop, because Direct3D
    // copies the sampling of 16 bricks to every place that calls it, and with `continue` as in
    // `render`.
    let ahead = first.y - first.x;
    var known = ahead;
    for (var i = 0; i < ahead + ray.count; i++) {
        let j = select(i - ahead, first.x + i, i < ahead);
        let v = ray.start + distance_of(ray, j) * ray.move_by;
        var next = i;
        if i >= known {
            let block = block_of(v);
            known = ahead + after_block(ray, j, block);
            next = select(known, i, is_mean || bound_of(block) > acc);
        }
        if next > i {
            i = next - 1;
            continue;
        }
        if hidden(v) {
            continue;
        }
        let x = sign * sample_volume(v);
        acc = select(max(acc, x), acc + x, is_mean);
        count += 1.0;
    }
    if count == 0.0 {
        return vec4f(params.outside, 0.0, 0.0, 1.0);
    }
    return vec4f(select(sign * acc, acc / count, is_mean), 0.0, 0.0, 1.0);
}

fn render(p: vec2f) -> vec4f {
    let ray = ray_of(p);
    var color = vec3f(0.0);
    var clear = 1.0;
    var light = vec2f(0.0);
    var part = -1;
    // Samples before this one are in a block that is known to have something. To ask for each of
    // them takes long without a graphics card.
    // Not with `continue` in a condition within a condition: the compiler of Direct3D 12 made a
    // black picture of that.
    var known = 0;
    for (var j = 0; j < ray.count; j++) {
        let v = ray.start + distance_of(ray, j) * ray.move_by;
        var next = j;
        if j >= known {
            let block = block_of(v);
            known = after_block(ray, j, block);
            next = select(known, j, is_seen(block));
        }
        if next > j {
            j = next - 1;
            continue;
        }
        if hidden(v) {
            continue;
        }
        let material = classify(sample_volume(v));
        if material.a <= 0.0 {
            continue;
        }
        var lit = material.rgb;
        if params.shaded != 0u {
            // The light costs six samples. In a draft faint ones take it from their neighbours.
            // The parts are the same for all rays: one that computes keeps those beside it waiting.
            if params.shaded != 2u || material.a >= FAINT || j / FAINT_STEP != part {
                light = light_at(v, ray.direction);
                part = j / FAINT_STEP;
            }
            lit = lit_by(lit, light);
        }
        let opacity = over(material.a, ray.gap);
        color += clear * opacity * lit;
        clear *= 1.0 - opacity;
        // What is behind changes the picture by a quarter of a step of 8 bits at most.
        if clear < 1e-3 {
            break;
        }
    }
    return vec4f(color + clear * params.background, 1.0);
}

// Three pixels: whether there is something, its distance in mm, and its value. Each is the
// four bytes of a number, as not every adapter can render to exact floats.
fn pick(pixel: i32) -> vec4f {
    // The parameters are those of one ray.
    let ray = ray_of(vec2f(0.0));
    var found = false;
    var place = 0.0;
    var value = 0.0;
    var clear = 1.0;
    var known = 0;
    for (var j = 0; j < ray.count; j++) {
        let t = distance_of(ray, j);
        let v = ray.start + t * ray.move_by;
        // Every block is seen in a projection.
        var next = j;
        if j >= known {
            let block = block_of(v);
            known = after_block(ray, j, block);
            next = select(known, j, is_seen(block));
        }
        if next > j {
            j = next - 1;
            continue;
        }
        if hidden(v) {
            continue;
        }
        let x = sample_volume(v);
        if params.mode == MAX || params.mode == MIN {
            let better = select((x < value), (x > value), params.mode == MAX);
            if !found || better {
                found = true;
                place = t;
                value = x;
            }
            continue;
        }
        clear *= 1.0 - over(classify(x).a, ray.gap);
        if 1.0 - clear >= params.threshold {
            found = true;
            place = t;
            value = x;
            break;
        }
    }
    var bits = u32(found);
    if pixel == 1 {
        bits = bitcast<u32>(place);
    } else if pixel == 2 {
        bits = bitcast<u32>(value);
    }
    return unpack4x8unorm(bits);
}
