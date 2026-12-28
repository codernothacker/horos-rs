// The slope of a volume in one texture, which raycast.rs adds to raycast.wgsl. Six samples would
// read 48 voxels, of which only these 32 are different.

fn voxel(x: i32, y: i32, z: i32) -> f32 {
    return textureLoad(brick0, vec3i(x, y, z), 0).r;
}

// Differences of the samples a voxel after and a voxel before, on each axis.
fn slope_at(v: vec3f) -> vec3f {
    let lo = floor(v);
    let i = vec3i(lo);
    let last = params.dims - 1;
    let o = clamp(i - 1, vec3i(0), last);
    let a = clamp(i, vec3i(0), last);
    let b = clamp(i + 1, vec3i(0), last);
    let c = clamp(i + 2, vec3i(0), last);
    let f = v - lo;
    let g = 1.0 - f;
    // The eight around the place, x first: in the slice before it and in the one after.
    let n = vec4f(voxel(a.x, a.y, a.z), voxel(b.x, a.y, a.z), voxel(a.x, b.y, a.z), voxel(b.x, b.y, a.z));
    let m = vec4f(voxel(a.x, a.y, b.z), voxel(b.x, a.y, b.z), voxel(a.x, b.y, b.z), voxel(b.x, b.y, b.z));
    // On each axis the four before those, and the four after them.
    let x0 = vec4f(voxel(o.x, a.y, a.z), voxel(o.x, b.y, a.z), voxel(o.x, a.y, b.z), voxel(o.x, b.y, b.z));
    let x3 = vec4f(voxel(c.x, a.y, a.z), voxel(c.x, b.y, a.z), voxel(c.x, a.y, b.z), voxel(c.x, b.y, b.z));
    let y0 = vec4f(voxel(a.x, o.y, a.z), voxel(b.x, o.y, a.z), voxel(a.x, o.y, b.z), voxel(b.x, o.y, b.z));
    let y3 = vec4f(voxel(a.x, c.y, a.z), voxel(b.x, c.y, a.z), voxel(a.x, c.y, b.z), voxel(b.x, c.y, b.z));
    let z0 = vec4f(voxel(a.x, a.y, o.z), voxel(b.x, a.y, o.z), voxel(a.x, b.y, o.z), voxel(b.x, b.y, o.z));
    let z3 = vec4f(voxel(a.x, a.y, c.z), voxel(b.x, a.y, c.z), voxel(a.x, b.y, c.z), voxel(b.x, b.y, c.z));
    let x = mix(vec4f(n.yw, m.yw) - x0, x3 - vec4f(n.xz, m.xz), f.x);
    let y = mix(vec4f(n.zw, m.zw) - y0, y3 - vec4f(n.xy, m.xy), f.y);
    let z = mix(m - z0, z3 - n, f.z);
    return vec3f(
        dot(x, vec4f(g.y * g.z, f.y * g.z, g.y * f.z, f.y * f.z)),
        dot(y, vec4f(g.x * g.z, f.x * g.z, g.x * f.z, f.x * f.z)),
        dot(z, vec4f(g.x * g.y, f.x * g.y, g.x * f.y, f.x * f.y)),
    );
}
