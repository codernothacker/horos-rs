// Two volumes in one picture. raycast.rs adds this and the textures of the second volume to
// raycast.wgsl when there is one; a picture of one volume has nothing of it.

struct Top {
    // Rows of the matrix from voxels of the first volume to those of this one.
    from_base: array<vec4f, 3>,
    dims: vec3i,
    // The value of the first entry of its table, and entries per value.
    first: f32,
    // As in `Params`.
    grid: vec3i,
    scale: f32,
    step: vec3i,
    unused: f32,
}

fn sample_top(v: vec3f) -> f32 {
    let lo = floor(v);
    let i = vec3i(lo);
    let last = top.dims - 1;
    return interpolate_top(clamp(i, vec3i(0), last), clamp(i + 1, vec3i(0), last), v - lo);
}

fn classify_top(x: f32) -> vec4f {
    let at = clamp((x - top.first) * top.scale, 0.0, f32(TABLE_LAST));
    let i = i32(at);
    return mix(top_transfer[i], top_transfer[min(i + 1, TABLE_LAST)], at - f32(i));
}

// How much of the light a material takes away per mm, as a logarithm: these can be added.
fn density(opacity: f32) -> f32 {
    if opacity >= 1.0 {
        return 1e6;
    }
    return -log(1.0 - opacity);
}

// The ray reaches from where it enters the first of both volumes to where it leaves the last.
// Each sample stands for a part of it, and each volume counts with the length that it has in
// that part. So the opacity of even material is right for both, wherever their sides are.
fn render_with_top(p: vec2f) -> vec4f {
    // Of the first volume, and inside the crop box.
    let ray = ray_of(p);
    let base = vec2f(ray.enter, ray.enter + ray.gap * f32(ray.count));
    let at = vec4f(ray.start, 1.0);
    let to = vec4f(ray.move_by, 0.0);
    let start = vec3f(dot(top.from_base[0], at), dot(top.from_base[1], at), dot(top.from_base[2], at));
    let move_by = vec3f(dot(top.from_base[0], to), dot(top.from_base[1], to), dot(top.from_base[2], to));
    var over_it = vec2f(params.near, 1e9);
    over_it = clip(start, move_by, vec3f(-0.5), vec3f(top.dims) - 0.5, over_it);
    over_it = clip(
        vec3f(dot(params.crop[0], at), dot(params.crop[1], at), dot(params.crop[2], at)),
        vec3f(dot(params.crop[0], to), dot(params.crop[1], to), dot(params.crop[2], to)),
        vec3f(-1.0),
        vec3f(1.0),
        over_it,
    );
    var all = base;
    if ray.count == 0 {
        all = over_it;
    } else if over_it.y > over_it.x {
        all = vec2f(min(base.x, over_it.x), max(base.y, over_it.y));
    }
    let length = all.y - all.x;
    var count = 0;
    var gap = 0.0;
    if length > 0.0 {
        count = clamp(i32(ceil(length / params.gap - 1e-3)), 1, params.max_count);
        gap = length / f32(count);
    }

    var color = vec3f(0.0);
    var clear = 1.0;
    for (var j = 0; j < count; j++) {
        let from_mm = all.x + f32(j) * gap;
        let part = vec2f(from_mm, from_mm + gap);
        var taken = 0.0;
        var light = vec3f(0.0);
        if ray.count > 0 {
            let inside = vec2f(max(part.x, base.x), min(part.y, base.y));
            let v = ray.start + 0.5 * (inside.x + inside.y) * ray.move_by;
            if inside.y > inside.x && is_seen(block_of(v)) && !hidden(v) {
                let material = classify(sample_volume(v));
                if material.a > 0.0 {
                    var lit = material.rgb;
                    if params.shaded != 0u {
                        lit = shade(lit, v, ray.direction);
                    }
                    let here = density(material.a) * (inside.y - inside.x);
                    taken += here;
                    light += here * lit;
                }
            }
        }
        let inside = vec2f(max(part.x, over_it.x), min(part.y, over_it.y));
        if inside.y > inside.x {
            let v = start + 0.5 * (inside.x + inside.y) * move_by;
            let material = classify_top(sample_top(v));
            if material.a > 0.0 {
                let here = density(material.a) * (inside.y - inside.x);
                taken += here;
                light += here * material.rgb;
            }
        }
        if taken <= 0.0 {
            continue;
        }
        let opacity = 1.0 - exp(-taken);
        color += clear * opacity * light / taken;
        clear *= 1.0 - opacity;
        // As in `render`.
        if clear < 1e-3 {
            break;
        }
    }
    return vec4f(color + clear * params.background, 1.0);
}
