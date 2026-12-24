// The pixels of one layer. display.rs puts its name in the place of LAYER, and adds its texture
// with `load_LAYER`, which depends on the format.

fn fetch_LAYER(l: Layer, at: vec2i) -> vec4f {
    let p = clamp(at, vec2i(0), l.size - 1);
    // The usual case. Software adapters are slow at dividing integers.
    if all(l.tile == l.size) {
        return load_LAYER(p, 0);
    }
    let t = p / l.tile;
    return load_LAYER(p - t * l.tile, t.y * l.tiles_x + t.x);
}

fn sample_LAYER(l: Layer, p: vec2f) -> vec4f {
    if (l.flags & LINEAR) == 0u {
        return fetch_LAYER(l, vec2i(floor(p + 0.5)));
    }
    let lo = floor(p);
    let f = p - lo;
    let i = vec2i(lo);
    let top = mix(fetch_LAYER(l, i), fetch_LAYER(l, i + vec2i(1, 0)), f.x);
    let bottom = mix(fetch_LAYER(l, i + vec2i(0, 1)), fetch_LAYER(l, i + vec2i(1, 1)), f.x);
    return mix(top, bottom, f.y);
}

// Straight-alpha colour. Alpha is 0 outside the image.
fn shade_LAYER(
    clut: texture_2d<f32>,
    lut: texture_2d<f32>,
    l: Layer,
    s: vec2f,
) -> vec4f {
    let p = vec2f(dot(l.row0.xy, s) + l.row0.z, dot(l.row1.xy, s) + l.row1.z);
    if any(p < vec2f(-0.5)) || any(p >= vec2f(l.size) - 0.5) {
        return vec4f(0.0);
    }
    let v = sample_LAYER(l, p);
    let invert = (l.flags & INVERT) != 0u;
    if (l.flags & COLOR) != 0u {
        return vec4f(select(v.rgb, 1.0 - v.rgb, invert), v.a);
    }
    var g = 0.0;
    if (l.flags & VOI_LUT) != 0u {
        g = apply_lut(v.r, lut, l.window);
    } else {
        g = apply_window(v.r, l.window, (l.flags & SIGMOID) != 0u);
    }
    if invert {
        g = 1.0 - g;
    }
    if (l.flags & CLUT) != 0u {
        return textureLoad(clut, vec2i(i32(floor(g * 255.0 + 0.5)), 0), 0);
    }
    return vec4f(g, g, g, 1.0);
}
