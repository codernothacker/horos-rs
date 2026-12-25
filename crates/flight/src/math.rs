use viewer_types::{Vec3, dot};

pub fn add(a: Vec3, n: f64, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + n * b[i])
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    add(a, -1.0, b)
}

pub fn length(v: Vec3) -> f64 {
    dot(v, v).sqrt()
}

pub fn unit(v: Vec3) -> Option<Vec3> {
    let n = length(v);
    (n.is_finite() && n > 1e-12).then(|| v.map(|x| x / n))
}

/// The part of `v` across the unit vector `along`, with length 1.
pub fn across(v: Vec3, along: Vec3) -> Option<Vec3> {
    unit(add(v, -dot(v, along), along)).filter(|_| length(add(v, -dot(v, along), along)) > 1e-6)
}
