// Bodies and surfaces of the volume in a volume rendering. raycast.rs adds this and the texture
// of the bodies to raycast.wgsl when there are any.

struct Solids {
    // Rows of the matrix from voxels of the volume to those of the bodies.
    from_base: array<vec4f, 3>,
    // From a gradient per voxel of the bodies to one per mm.
    inverse: array<vec4f, 3>,
    dims: vec3i,
    // Not 0 when there are bodies.
    bodies: u32,
    // Ambient, diffuse, specular, power.
    light: vec4f,
    // Colour and opacity of four bodies and of two surfaces of the volume.
    colors: array<vec4f, 6>,
    // Of the surfaces: what is not below them is inside.
    values: vec2f,
    // Not 0 when the volume itself is not seen.
    alone: u32,
    unused: u32,
}

// The surfaces, after four bodies; and the volume itself.
const SURFACE: i32 = 4;
const MATERIAL: i32 = 6;

struct Walk {
    color: vec3f,
    clear: f32,
    found: bool,
    place: f32,
    value: f32,
}

fn to_body(v: vec3f) -> vec3f {
    let at = vec4f(v, 1.0);
    return vec3f(dot(solids.from_base[0], at), dot(solids.from_base[1], at), dot(solids.from_base[2], at));
}

fn body_voxel(i: vec3i) -> vec4f {
    return textureLoad(bodies, i, 0);
}

// How deep a place is inside of each body: above 0. Every body ends before its texture does.
fn bodies_at(b: vec3f) -> vec4f {
    let lo = floor(b);
    let i = vec3i(lo);
    if any(i < vec3i(0)) || any(i + 1 >= solids.dims) {
        return vec4f(-0.5);
    }
    // Written out, because the software adapter of Windows takes long for a loop with choices.
    let f = b - lo;
    let g = 1.0 - f;
    var sum = g.x * g.y * g.z * body_voxel(i);
    sum += f.x * g.y * g.z * body_voxel(i + vec3i(1, 0, 0));
    sum += g.x * f.y * g.z * body_voxel(i + vec3i(0, 1, 0));
    sum += f.x * f.y * g.z * body_voxel(i + vec3i(1, 1, 0));
    sum += g.x * g.y * f.z * body_voxel(i + vec3i(0, 0, 1));
    sum += f.x * g.y * f.z * body_voxel(i + vec3i(1, 0, 1));
    sum += g.x * f.y * f.z * body_voxel(i + vec3i(0, 1, 1));
    sum += f.x * f.y * f.z * body_voxel(i + vec3i(1, 1, 1));
    return sum - 0.5;
}

// The samples of a ray that can be inside of a body: from the first one to before the second.
fn among_bodies(ray: Ray) -> vec2i {
    if !any(vec4<bool>(
        solids.colors[0].a > 0.0,
        solids.colors[1].a > 0.0,
        solids.colors[2].a > 0.0,
        solids.colors[3].a > 0.0,
    )) || ray.count == 0 {
        return vec2i(0);
    }
    let start = to_body(ray.start);
    let part = clip(
        start,
        to_body(ray.start + ray.move_by) - start,
        vec3f(0.0),
        vec3f(solids.dims - 1),
        vec2f(ray.enter, ray.enter + ray.gap * f32(ray.count)),
    );
    if part.y < part.x {
        return vec2i(0);
    }
    // One more at both ends, whatever is rounded. There is no body so near to the edge.
    let ends = (part - ray.enter) / ray.gap - 0.5;
    return clamp(vec2i(floor(ends)) + vec2i(-1, 3), vec2i(0), vec2i(ray.count));
}

// As `shade`, also for a body, whose light is that of all surfaces.
fn shade_solid(color: vec3f, v: vec3f, direction: vec3f, what: i32) -> vec3f {
    var slope = vec3f(0.0);
    let b = to_body(v);
    for (var i = 0; i < 6; i++) {
        let axis = i >> 1u;
        let side = f32(i & 1) * 2.0 - 1.0;
        let offset = side * vec3f(f32(axis == 0), f32(axis == 1), f32(axis == 2));
        if what < SURFACE {
            slope += side * bodies_at(b + offset)[what] * solids.inverse[axis].xyz;
        } else {
            slope += side * sample_volume(v + offset) * params.inverse[axis].xyz;
        }
    }
    let size = length(slope);
    var light = solids.light;
    if what == MATERIAL {
        light = params.light;
    }
    var facing = 1.0;
    if size > 0.0 {
        facing = min(abs(dot(slope / size, direction)), 1.0);
    } else if what == MATERIAL {
        return color;
    }
    let shine = light.z * exp(light.w * log(max(facing, 1e-6)));
    let lit = min(color * (light.x + light.y * facing) + shine, vec3f(1.0));
    if what == MATERIAL {
        return mix(color, lit, min(size / params.steep, 1.0));
    }
    return lit;
}

// Along the ray, and for `seek` only to where the opacity reaches the threshold.
fn walk(p: vec2f, seek: bool) -> Walk {
    let ray = ray_of(p);
    var out: Walk;
    out.clear = 1.0;
    // Outside of everything: where the crop box cuts a body, one sees its flat inside.
    var body_before = vec4f(-0.5);
    var surface_before = vec2f(-1.0);
    let body_seen = vec4<bool>(
        solids.colors[0].a > 0.0,
        solids.colors[1].a > 0.0,
        solids.colors[2].a > 0.0,
        solids.colors[3].a > 0.0,
    );
    let surface_seen = vec2<bool>(solids.colors[4].a > 0.0, solids.colors[5].a > 0.0);
    let among = among_bodies(ray);
    // The volume is read for itself, for its surfaces, and for the value at what is looked for.
    let reads = solids.alone == 0u || any(surface_seen) || seek;
    let ends = select(among, vec2i(0, ray.count), reads);
    // Its surfaces are also where it is clear, and what is looked for has a value there.
    let only_seen = !any(surface_seen) && !seek;
    var met = array<f32, 6>();
    // As in `render`: whether the block is clear in which the samples before this one are.
    var known = 0;
    var clear_block = false;
    for (var j = ends.x; j < ends.y; j++) {
        let t = distance_of(ray, j);
        let v = ray.start + t * ray.move_by;
        let is_among = j >= among.x && j < among.y;
        var clear_here = false;
        if reads && only_seen {
            if j >= known {
                let block = block_of(v);
                known = after_block(ray, j, block);
                clear_block = !is_seen(block);
            }
            clear_here = clear_block;
            if clear_here && !is_among {
                // No body was left here: they end before what is among them does.
                j = select(known, min(known, among.x), j < among.x) - 1;
                continue;
            }
        }
        // Hiding parts of the volume leaves the bodies.
        var there = false;
        var x = 0.0;
        if reads && !clear_here {
            there = !hidden(v);
            if there {
                x = sample_volume(v);
            }
        }
        var body = vec4f(-0.5);
        if is_among {
            body = bodies_at(to_body(v));
        }
        let surface = select(vec2f(-1.0), x - solids.values, there);
        var own = vec4f(0.0);
        if there && solids.alone == 0u {
            own = classify(x);
            if own.a > 0.0 {
                own.a = over(own.a, ray.gap);
            }
        }
        // What the ray went through since the sample before, the nearest first, and then the
        // material of this one. Nearly everywhere there is nothing.
        let bodies_met = body_seen & ((body_before < vec4f(0.0)) != (body < vec4f(0.0)));
        let surfaces_met = surface_seen & ((surface_before < vec2f(0.0)) != (surface < vec2f(0.0)));
        let any_met = any(bodies_met) || any(surfaces_met);
        if any_met {
            let b = select(vec4f(2.0), body_before / (body_before - body), bodies_met);
            let s = select(vec2f(2.0), surface_before / (surface_before - surface), surfaces_met);
            met = array<f32, 6>(b.x, b.y, b.z, b.w, s.x, s.y);
        }
        body_before = body;
        surface_before = surface;
        if !any_met && own.a <= 0.0 {
            continue;
        }
        for (var k = 0; k < 7; k++) {
            var what = MATERIAL;
            var first = 1.5;
            if any_met {
                for (var i = 0; i < 6; i++) {
                    if met[i] < first {
                        first = met[i];
                        what = i;
                    }
                }
            }
            var material = own;
            var place = t;
            if what != MATERIAL {
                met[what] = 2.0;
                material = solids.colors[what];
                if j > 0 {
                    place = t - (1.0 - first) * ray.gap;
                }
            }
            if material.a > 0.0 {
                if !seek {
                    var lit = material.rgb;
                    if what != MATERIAL && j == 0 {
                        lit = min(lit * (solids.light.x + solids.light.y) + solids.light.z, vec3f(1.0));
                    } else if what != MATERIAL || params.shaded != 0u {
                        lit = shade_solid(lit, ray.start + place * ray.move_by, ray.direction, what);
                    }
                    out.color += out.clear * material.a * lit;
                }
                out.clear *= 1.0 - material.a;
                if seek && 1.0 - out.clear >= params.threshold {
                    out.found = true;
                    out.place = place;
                    out.value = x;
                    return out;
                }
            }
            if what == MATERIAL {
                break;
            }
        }
        if out.clear < 1e-3 {
            break;
        }
    }
    return out;
}

fn render_solids(p: vec2f) -> vec4f {
    let found = walk(p, false);
    return vec4f(found.color + found.clear * params.background, 1.0);
}

fn pick_solids(pixel: i32) -> vec4f {
    let found = walk(vec2f(0.0), true);
    var bits = u32(found.found);
    if pixel == 1 {
        bits = bitcast<u32>(found.place);
    } else if pixel == 2 {
        bits = bitcast<u32>(found.value);
    }
    return unpack4x8unorm(bits);
}
