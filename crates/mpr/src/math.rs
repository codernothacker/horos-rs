use viewer_types::{Vec3, cross, dot};

pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i])
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}

pub fn scale(a: Vec3, k: f64) -> Vec3 {
    a.map(|v| v * k)
}

/// `a + b * k`
pub fn along(a: Vec3, b: Vec3, k: f64) -> Vec3 {
    std::array::from_fn(|i| a[i] + b[i] * k)
}

pub fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// Of a vector that is known not to be zero.
pub fn unit(a: Vec3) -> Vec3 {
    scale(a, 1.0 / length(a))
}

pub fn finite(a: Vec3) -> bool {
    a.iter().all(|v| v.is_finite())
}

/// Right-handed rotation about a unit axis.
pub fn rotate(v: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    let (s, c) = angle.sin_cos();
    let side = cross(axis, v);
    let k = dot(axis, v) * (1.0 - c);
    std::array::from_fn(|i| v[i] * c + side[i] * s + axis[i] * k)
}
