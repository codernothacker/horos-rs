// display.rs adds the functions of display_layer.wgsl for each layer.

struct Layer {
    // Viewport pixels -> image (column, row). Integers are pixel centres.
    row0: vec4f,
    row1: vec4f,
    size: vec2i,
    tile: vec2i,
    // Lower edge, upper edge, centre, width; see window_coefficients in display.rs.
    // With VOI_LUT: first value mapped and index of the last entry.
    window: vec4f,
    tiles_x: i32,
    flags: u32,
    opacity: f32,
    pad: u32,
}

struct Params {
    base: Layer,
    overlay: Layer,
    background: vec4f,
    origin: vec2f,
    srgb_target: u32,
    has_overlay: u32,
}

const LINEAR: u32 = 1u;
const INVERT: u32 = 2u;
const COLOR: u32 = 4u;
const CLUT: u32 = 8u;
const SIGMOID: u32 = 16u;
const VOI_LUT: u32 = 32u;
// Entries per row of a VOI LUT texture; see upload.rs.
const LUT_ROW: i32 = 256;

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(2) var base_clut: texture_2d<f32>;
@group(0) @binding(4) var overlay_clut: texture_2d<f32>;
@group(0) @binding(5) var base_lut: texture_2d<f32>;
@group(0) @binding(6) var overlay_lut: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

// PS3.3 C.11.2.1.2.1 LINEAR, C.11.2.1.3.1 SIGMOID and C.11.2.1.3.2 LINEAR_EXACT, with the
// branches of viewer_types::Window. The uniform carries the coefficients of whichever was
// chosen.
fn apply_window(x: f32, w: vec4f, sigmoid: bool) -> f32 {
    if x <= w.x {
        return 0.0;
    } else if x > w.y {
        return 1.0;
    }
    let t = (x - w.z) / w.w;
    if sigmoid {
        return 1.0 / (1.0 + exp(-4.0 * t));
    }
    return clamp(t + 0.5, 0.0, 1.0);
}

fn lut_entry(lut: texture_2d<f32>, i: i32) -> f32 {
    return textureLoad(lut, vec2i(i % LUT_ROW, i / LUT_ROW), 0).r;
}

// PS3.3 C.11.2.1.1, as viewer_types::VoiLut::fraction.
fn apply_lut(x: f32, lut: texture_2d<f32>, w: vec4f) -> f32 {
    let at = clamp(x - w.x, 0.0, w.y);
    let i = i32(floor(at));
    let next = min(i + 1, i32(w.y));
    return mix(lut_entry(lut, i), lut_entry(lut, next), at - floor(at));
}

fn srgb_to_linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

fn shown(position: vec4f) -> vec3f {
    let s = position.xy - params.origin;
    var rgb = params.background.rgb;
    let base = shade_base(base_clut, base_lut, params.base, s);
    rgb = mix(rgb, base.rgb, base.a);
    if params.has_overlay != 0u {
        let over = shade_overlay(overlay_clut, overlay_lut, params.overlay, s);
        rgb = mix(rgb, over.rgb, over.a * params.overlay.opacity);
    }
    return rgb;
}

fn encoded(rgb: vec3f) -> vec4f {
    // Display values are already in the monitor's code-value space. An sRGB target would
    // encode them a second time, so undo that first.
    if params.srgb_target != 0u {
        return vec4f(srgb_to_linear(rgb), 1.0);
    }
    return vec4f(rgb, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return encoded(shown(position));
}

// For one eye behind a coloured glass, which sees only how bright something is. The weights
// are those of ITU-R BT.601; the reference on the CPU in stereo.rs of the app has them too.
@fragment
fn fs_grey(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return encoded(vec3f(dot(shown(position), vec3f(0.299, 0.587, 0.114))));
}
