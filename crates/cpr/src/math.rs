use viewer_types::{Vec3, cross, dot};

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

/// `None` for a vector that is zero, very short or not finite.
pub fn unit(a: Vec3) -> Option<Vec3> {
    let l = length(a);
    (l > 1e-9 && l.is_finite()).then(|| scale(a, 1.0 / l))
}

/// The part of `a` across the unit vector `axis`.
pub fn reject(a: Vec3, axis: Vec3) -> Vec3 {
    along(a, axis, -dot(a, axis))
}

pub fn finite(a: Vec3) -> bool {
    a.iter().all(|v| v.is_finite())
}

/// Turns `v`, which is across the unit vector `axis`, about it. Right-handed.
pub fn turn(v: Vec3, axis: Vec3, angle: f64) -> Vec3 {
    let (s, c) = angle.sin_cos();
    along(scale(v, c), cross(axis, v), s)
}

/// Integral of `f` from `a` to `b` with the five-point rule of Gauss and Legendre.
pub fn integrate(f: impl Fn(f64) -> f64, a: f64, b: f64) -> f64 {
    const NODES: [(f64, f64); 3] = [
        (0.0, 0.568_888_888_888_888_9),
        (0.538_469_310_105_683_1, 0.478_628_670_499_366_47),
        (0.906_179_845_938_664, 0.236_926_885_056_189_08),
    ];
    let (middle, half) = ((a + b) / 2.0, (b - a) / 2.0);
    let mut sum = NODES[0].1 * f(middle);
    for (x, w) in &NODES[1..] {
        sum += w * (f(middle - half * x) + f(middle + half * x));
    }
    sum * half
}

/// A root of `f`, which has `f(low) <= 0 <= f(high)`. `f` returns value and derivative. Always
/// ends, and always inside `low..=high`.
pub fn root(f: impl Fn(f64) -> (f64, f64), mut low: f64, mut high: f64, start: f64) -> f64 {
    let mut x = start.clamp(low, high);
    for _ in 0..60 {
        let (value, slope) = f(x);
        if value > 0.0 {
            high = x;
        } else {
            low = x;
        }
        let newton = x - value / slope;
        let next = if newton > low && newton < high {
            newton
        } else if (newton - x).abs() < 1e-13 {
            return x;
        } else {
            (low + high) / 2.0
        };
        if (next - x).abs() < 1e-13 * (1.0 + x.abs()) {
            return next;
        }
        x = next;
    }
    x
}
