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

// How deep a place is inside of each body: above 0. Every body ends before its texture does.
fn bodies_at(b: vec3f) -> vec4f {
    let lo = floor(b);
    let i = vec3i(lo);
    if any(i < vec3i(0)) || any(i + 1 >= solids.dims) {
        return vec4f(-0.5);
    }
    let f = b - lo;
    var sum = vec4f(0.0);
    for (var c = 0; c < 8; c++) {
        let side = vec3i(c & 1, (c >> 1u) & 1, (c >> 2u) & 1);
        let w = select(1.0 - f, f, side == vec3i(1));
        sum += w.x * w.y * w.z * textureLoad(bodies, i + side, 0);
    }
    return sum - 0.5;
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
    for (var j = 0; j < ray.count; j++) {
        let t = distance_of(ray, j);
        let v = ray.start + t * ray.move_by;
        // Hiding parts of the volume leaves the bodies.
        let there = !hidden(v);
        var x = 0.0;
        if there {
            x = sample_volume(v);
        }
        var body = vec4f(-0.5);
        if solids.bodies != 0u {
            body = bodies_at(to_body(v));
        }
        let surface = select(vec2f(-1.0), x - solids.values, there);
        // What the ray went through since the sample before, the nearest first, and then the
        // material of this one.
        var met = array<f32, 6>(2.0, 2.0, 2.0, 2.0, 2.0, 2.0);
        var any_met = false;
        for (var i = 0; i < 6; i++) {
            if solids.colors[i].a <= 0.0 {
                continue;
            }
            var a = 0.0;
            var z = 0.0;
            if i < SURFACE {
                a = body_before[i];
                z = body[i];
            } else {
                a = surface_before[i - SURFACE];
                z = surface[i - SURFACE];
            }
            if (a < 0.0) != (z < 0.0) {
                met[i] = a / (a - z);
                any_met = true;
            }
        }
        body_before = body;
        surface_before = surface;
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
            var material = vec4f(0.0);
            var place = t;
            if what != MATERIAL {
                met[what] = 2.0;
                material = solids.colors[what];
                if j > 0 {
                    place = t - (1.0 - first) * ray.gap;
                }
            } else if there && solids.alone == 0u {
                material = classify(x);
                material.a = over(material.a, ray.gap);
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
