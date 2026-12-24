//! Colours as DICOM stores them: CIELab for white D50, scaled to 16 bits (PS3.3
//! C.10.7.1.1). The numbers are those of sRGB adapted to D50 (Bradford).

const WHITE: [f64; 3] = [0.964_22, 1.0, 0.825_21];
const TO_XYZ: [[f64; 3]; 3] = [
    [0.436_074_7, 0.385_064_9, 0.143_080_4],
    [0.222_504_5, 0.716_878_6, 0.060_616_9],
    [0.013_932_2, 0.097_104_5, 0.714_173_3],
];
const TO_RGB: [[f64; 3]; 3] = [
    [3.133_856_1, -1.616_866_7, -0.490_614_6],
    [-0.978_768_4, 1.916_141_5, 0.033_454_0],
    [0.071_945_3, -0.228_991_4, 1.405_242_7],
];

fn multiply(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

pub(crate) fn to_cielab(rgb: [f32; 3]) -> [u16; 3] {
    let linear = rgb.map(|c| {
        let c = f64::from(c).clamp(0.0, 1.0);
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let xyz = multiply(TO_XYZ, linear);
    let [x, y, z] = std::array::from_fn(|i| {
        let t = xyz[i] / WHITE[i];
        if t > 216.0 / 24389.0 {
            t.cbrt()
        } else {
            (24389.0 / 27.0 * t + 16.0) / 116.0
        }
    });
    let scaled = |v: f64, range: f64| (v / range * 65535.0).round().clamp(0.0, 65535.0) as u16;
    [
        scaled(116.0 * y - 16.0, 100.0),
        scaled(500.0 * (x - y) + 128.0, 255.0),
        scaled(200.0 * (y - z) + 128.0, 255.0),
    ]
}

pub(crate) fn from_cielab(lab: [u16; 3]) -> [f32; 3] {
    let v = lab.map(|v| f64::from(v) / 65535.0);
    let y = (v[0] * 100.0 + 16.0) / 116.0;
    let x = y + (v[1] * 255.0 - 128.0) / 500.0;
    let z = y - (v[2] * 255.0 - 128.0) / 200.0;
    let f = [x, y, z];
    let xyz = std::array::from_fn(|i| {
        let cube = f[i].powi(3);
        let t = if cube > 216.0 / 24389.0 {
            cube
        } else {
            (116.0 * f[i] - 16.0) * 27.0 / 24389.0
        };
        t * WHITE[i]
    });
    multiply(TO_RGB, xyz).map(|c| {
        let c = c.clamp(0.0, 1.0);
        let c = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        c as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colours() {
        // White: L* 100, a* 0, b* 0. Red in D50: 54.29, 80.80, 69.89 (Lindbloom).
        assert_eq!(to_cielab([1.0; 3]), [65535, 32896, 32896]);
        let red = to_cielab([1.0, 0.0, 0.0]).map(f64::from);
        let expected = [
            54.29 / 100.0,
            (80.80 + 128.0) / 255.0,
            (69.89 + 128.0) / 255.0,
        ];
        for (got, want) in red.into_iter().zip(expected) {
            assert!((got / 65535.0 - want).abs() < 2e-4, "{got} {want}");
        }
    }

    #[test]
    fn there_and_back() {
        for rgb in [[0.0, 1.0, 0.0], [0.2, 0.4, 0.8], [0.0; 3], [1.0, 0.5, 0.01]] {
            let back = from_cielab(to_cielab(rgb));
            for (a, b) in rgb.into_iter().zip(back) {
                assert!((a - b).abs() < 2e-3, "{rgb:?} {back:?}");
            }
        }
    }
}
