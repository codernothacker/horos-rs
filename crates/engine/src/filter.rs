//! Convolution filters: small matrices that sharpen, smooth or find edges. They work on the
//! pixel values and not on the grey levels of the screen.

use serde::{Deserialize, Serialize};
use viewer_types::{Frame, Pixels};

use crate::source::{CancelToken, LoadError};

/// A matrix of whole numbers that is laid over the neighbours of every pixel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kernel {
    pub name: String,
    /// Rows and columns: 3 or 5.
    pub size: usize,
    /// The sum is divided by this. With 0 it stays as it is.
    pub normalization: i32,
    /// Row by row.
    pub matrix: Vec<i32>,
}

/// Larger numbers are most likely a mistake in typing.
pub const LARGEST_WEIGHT: i32 = 32_767;

/// Those of Horos, sorted by name as in its menu. `None` divides by the sum of the matrix.
type Known = (&'static str, Option<i32>, &'static [i32]);
const KNOWN: [Known; 22] = [
    (
        "Basic Smooth 5x5",
        Some(60),
        &[
            1, 1, 1, 1, 1, 1, 4, 4, 4, 1, 1, 4, 12, 4, 1, 1, 4, 4, 4, 1, 1, 1, 1, 1, 1,
        ],
    ),
    ("Blur 3x3", None, &[1, 2, 1, 2, 4, 2, 1, 2, 1]),
    (
        "Blur 5x5",
        None,
        &[
            1, 1, 2, 1, 1, 1, 2, 3, 2, 1, 2, 3, 4, 3, 2, 1, 2, 3, 2, 1, 1, 1, 2, 1, 1,
        ],
    ),
    (
        "Bone Filter 3x3",
        Some(1),
        &[-1, -1, -1, -1, 9, -1, -1, -1, -1],
    ),
    ("Edge 3x3", None, &[1, -2, 1, -2, 4, -2, 1, -2, 1]),
    ("Emboss", None, &[-1, 0, 0, 0, 0, 0, 0, 0, 1]),
    ("Emboss diagonal", None, &[0, 1, 0, -1, 0, 1, 0, -1, 0]),
    ("Emboss heavy", None, &[-1, -1, 0, -1, 0, 1, 0, 1, 1]),
    ("Emboss north", None, &[1, 2, 1, 0, 0, 0, -1, -2, -1]),
    ("Emboss west", None, &[1, 0, -1, 2, 0, -2, 1, 0, -1]),
    ("Excessive edges", None, &[1, 1, 1, 1, -7, 1, 1, 1, 1]),
    (
        "Gaussian blur",
        None,
        &[
            1, 1, 2, 1, 1, 1, 2, 4, 2, 1, 2, 4, 8, 4, 2, 1, 2, 4, 2, 1, 1, 1, 2, 1, 1,
        ],
    ),
    (
        "Hat",
        None,
        &[
            0, 0, -1, 0, 0, 0, -1, -2, -1, 0, -1, -2, 16, -2, -1, 0, -1, -2, -1, 0, 0, 0, -1, 0, 0,
        ],
    ),
    (
        "Highpass 5x5",
        None,
        &[
            0, -1, -1, -1, 0, -1, 2, -4, 2, -1, -1, -4, 13, -4, -1, -1, 2, -4, 2, -1, 0, -1, -1,
            -1, 0,
        ],
    ),
    (
        "Inverted blur",
        None,
        &[
            3, 3, 2, 3, 3, 3, 2, 1, 2, 3, 2, 1, 0, 1, 2, 3, 2, 1, 2, 3, 3, 3, 2, 3, 3,
        ],
    ),
    (
        "Laplacian",
        None,
        &[
            -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, 24, -1, -1, -1, -1, -1, -1, -1, -1, -1,
            -1, -1, -1,
        ],
    ),
    ("Laplacian 4", None, &[0, -1, 0, -1, 4, -1, 0, -1, 0]),
    ("Laplacian 8", None, &[-1, -1, -1, -1, 8, -1, -1, -1, -1]),
    ("Lowpass", None, &[1; 9]),
    (
        "Negative blur",
        None,
        &[
            0, 0, -1, 0, 0, 0, -1, -2, -1, 0, -1, -2, -3, -2, -1, 0, -1, -2, -1, 0, 0, 0, -1, 0, 0,
        ],
    ),
    ("Sharpen 3x3", None, &[-1, 0, -1, 0, 7, 0, -1, 0, -1]),
    (
        SHARPEN,
        None,
        &[
            -1, -1, -1, -1, -1, -1, 2, 2, 2, -1, -1, 2, 8, 2, -1, -1, 2, 2, 2, -1, -1, -1, -1, -1,
            -1,
        ],
    ),
];

/// What the button "Sharpen" of a subtraction uses.
const SHARPEN: &str = "Sharpen 5x5";

impl Kernel {
    /// Those of Horos, by name.
    pub fn known() -> Vec<Self> {
        let kernel = |(name, normalization, matrix): &Known| Self {
            name: (*name).into(),
            size: if matrix.len() == 9 { 3 } else { 5 },
            normalization: normalization.unwrap_or_else(|| matrix.iter().sum()),
            matrix: matrix.to_vec(),
        };
        KNOWN.iter().map(kernel).collect()
    }

    pub fn sharpen() -> Self {
        let mut all = Self::known().into_iter();
        all.find(|k| k.name == SHARPEN).unwrap_or_default()
    }

    /// Leaves every pixel as it is, to begin a new one with.
    pub fn identity(size: usize) -> Self {
        let mut matrix = vec![0; size * size];
        matrix[size * size / 2] = 1;
        Self {
            name: String::new(),
            size,
            normalization: 1,
            matrix,
        }
    }

    pub fn sum(&self) -> i32 {
        self.matrix.iter().fold(0, |a, b| a.saturating_add(*b))
    }

    /// The same numbers in the middle of a larger matrix, or the middle of a smaller one.
    pub fn resized(&self, size: usize) -> Self {
        let mut out = Self {
            matrix: vec![0; size * size],
            size,
            ..self.clone()
        };
        let shift = size as i32 / 2 - self.size as i32 / 2;
        for (i, v) in self.matrix.iter().enumerate() {
            let (x, y) = ((i % self.size) as i32, (i / self.size) as i32);
            let at = [x + shift, y + shift];
            if at.iter().all(|n| (0..size as i32).contains(n)) {
                out.matrix[at[1] as usize * size + at[0] as usize] = *v;
            }
        }
        out
    }

    /// Why it cannot be used.
    pub fn check(&self) -> Result<(), &'static str> {
        let limits = -LARGEST_WEIGHT..=LARGEST_WEIGHT;
        match () {
            _ if self.name.trim().is_empty() => Err("The filter needs a name."),
            _ if !matches!(self.size, 3 | 5) || self.matrix.len() != self.size * self.size => {
                Err("The matrix must have 3 x 3 or 5 x 5 numbers.")
            }
            _ if self.matrix.iter().any(|v| !limits.contains(v)) => {
                Err("A number of the matrix is too large.")
            }
            _ if self.matrix.iter().all(|v| *v == 0) => {
                Err("All numbers of the matrix are 0, so nothing would be left of the image.")
            }
            _ => Ok(()),
        }
    }

    fn divisor(&self) -> i32 {
        if self.normalization == 0 {
            1
        } else {
            self.normalization
        }
    }

    /// Column and row beside the pixel, and what its value counts.
    fn weights(&self) -> impl Iterator<Item = (isize, isize, i32)> + '_ {
        let half = (self.size / 2) as isize;
        let weights = self.matrix.iter().enumerate();
        let weights = weights.map(move |(i, w)| {
            let (x, y) = ((i % self.size) as isize, (i / self.size) as isize);
            (x - half, y - half, *w)
        });
        weights.filter(|w| w.2 != 0)
    }
}

/// The pixels of an image after a filter. At the edge the outermost pixels go on. The matrix
/// is laid on the image as it is written, without being turned.
///
/// The colours of an image are filtered one by one, and what gets too bright or too dark is
/// cut to 0 to 255.
pub fn filtered(frame: &Frame, kernel: &Kernel, cancel: &CancelToken) -> Result<Pixels, LoadError> {
    kernel.check().map_err(LoadError::decode)?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let no_memory = |_| LoadError::decode("There is not enough free memory.");
    let row_of = |y: usize, by: isize| y.saturating_add_signed(by).min(height - 1);
    let wrong = || LoadError::decode("The image has not as many pixels as it says.");
    match &frame.pixels {
        Pixels::Gray(values) => {
            if values.len() != width * height {
                return Err(wrong());
            }
            let mut out: Vec<f32> = Vec::new();
            out.try_reserve_exact(values.len()).map_err(no_memory)?;
            let divisor = kernel.divisor() as f32;
            let weights: Vec<_> = kernel
                .weights()
                .map(|(x, y, w)| (x, y, w as f32 / divisor))
                .collect();
            let mut line = vec![0.0_f32; width];
            for y in 0..height {
                if y % 32 == 0 {
                    cancel.check()?;
                }
                line.fill(0.0);
                for (dx, dy, w) in &weights {
                    let from = &values[row_of(y, *dy) * width..][..width];
                    add_row(&mut line, from, *dx, |sum, v| *sum += w * v);
                }
                out.extend_from_slice(&line);
            }
            Ok(Pixels::Gray(out.into()))
        }
        Pixels::Rgba8(values) => {
            if values.len() != width * height * 4 {
                return Err(wrong());
            }
            let mut out: Vec<u8> = Vec::new();
            out.try_reserve_exact(values.len()).map_err(no_memory)?;
            let divisor = i64::from(kernel.divisor());
            let (pixels, _) = values.as_chunks::<4>();
            let mut line = vec![[0_i64; 3]; width];
            for y in 0..height {
                if y % 32 == 0 {
                    cancel.check()?;
                }
                line.fill([0; 3]);
                for (dx, dy, w) in kernel.weights() {
                    let from = &pixels[row_of(y, dy) * width..][..width];
                    add_row(&mut line, from, dx, |sum, v| {
                        for (s, v) in sum.iter_mut().zip(v) {
                            *s += i64::from(w) * i64::from(v);
                        }
                    });
                }
                for (sum, old) in line.iter().zip(&pixels[y * width..]) {
                    let [r, g, b] = sum.map(|s| rounded(s, divisor));
                    out.extend_from_slice(&[r, g, b, old[3]]);
                }
            }
            Ok(Pixels::Rgba8(out.into()))
        }
    }
}

fn rounded(sum: i64, divisor: i64) -> u8 {
    let (sum, divisor) = if divisor < 0 {
        (-sum, -divisor)
    } else {
        (sum, divisor)
    };
    (sum + divisor / 2).div_euclid(divisor).clamp(0, 255) as u8
}

/// Adds a row of the image that lies `by` columns beside the sums.
fn add_row<S, V: Copy>(sums: &mut [S], from: &[V], by: isize, add: impl Fn(&mut S, V)) {
    let width = sums.len();
    let left = by.min(0).unsigned_abs().min(width);
    let right = (by.max(0) as usize).min(width);
    // At both ends the outermost pixel stands for those that are not there.
    for sum in &mut sums[..left] {
        add(sum, from[0]);
    }
    let middle = &from[right..width - left];
    for (sum, v) in sums[left..width - right].iter_mut().zip(middle) {
        add(sum, *v);
    }
    for sum in &mut sums[width - right..] {
        add(sum, from[width - 1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_types::VoiFunction;

    fn frame(width: u32, height: u32, pixels: Pixels) -> Frame {
        Frame {
            width,
            height,
            pixels,
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        }
    }

    fn known(name: &str) -> Kernel {
        let mut all = Kernel::known().into_iter();
        all.find(|k| k.name == name).unwrap()
    }

    /// 6 x 5 values, and what `vImageConvolve_PlanarF` of macOS makes of them with
    /// `kvImageEdgeExtend`, which is what Horos calls.
    const VALUES: [f32; 30] = [
        -5., 5., 29., 26., -4., 21., 19., 31., 16., 15., 28., 14., 14., 28., 15., 16., 31., 19.,
        21., -4., 26., 29., 5., -5., -1., 17., 8., 13., 32., 24.,
    ];
    const DIAGONAL: [f32; 30] = [
        -14., 8., 34., -22., -37., 32., -7., -26., -2., 22., -36., -12., 12., 36., -22., 2., 26.,
        7., -10., 16., 40., -18., -35., -15., 40., -12., 14., 40., -16., -37.,
    ];
    const EMBOSS: [f32; 30] = [
        36., 21., 10., -1., -12., 18., 33., 20., 11., 2., -7., 23., -23., 7., -2., -11., -20.,
        -33., 3., -6., -15., 17., 8., -7., -4., -13., 17., 6., -5., 19.,
    ];
    const GAUSS: [f32; 30] = [
        6.46154, 12.78846, 17.48077, 18.48077, 15.46154, 17.17308, 13.75, 17.09615, 18.28846,
        18.30769, 17.30769, 16.03846, 14.40385, 16.61539, 17.80769, 18.80769, 18.59616, 16.19231,
        13.03846, 14.11538, 16.88461, 18.07692, 17.07692, 13.53846, 7.50000, 11.11539, 14.32692,
        17.69231, 20.28846, 19.28846,
    ];

    #[test]
    fn grey_values_are_those_of_the_library_that_horos_uses() {
        let image = frame(6, 5, Pixels::Gray(VALUES.to_vec().into()));
        for (name, wanted) in [
            ("Emboss diagonal", DIAGONAL),
            ("Emboss", EMBOSS),
            ("Gaussian blur", GAUSS),
        ] {
            let made = filtered(&image, &known(name), &CancelToken::default()).unwrap();
            let Pixels::Gray(made) = made else { panic!() };
            for (i, (a, b)) in made.iter().zip(wanted).enumerate() {
                assert!((a - b).abs() < 2e-5, "{name} {i}: {a} {b}");
            }
        }
    }

    /// The same with `vImageConvolve_ARGB8888`.
    #[test]
    fn colours_are_those_of_the_library_that_horos_uses() {
        let blur = [
            49, 44, 50, 45, 113, 52, 66, 140, 50, 103, 103, 74, 140, 130, 108, 167, 198, 118, 135,
            70, 142, 83, 122, 130, 56, 133, 109, 77, 112, 114, 114, 139, 129, 142, 175, 125, 181,
            104, 153, 145, 124, 138, 86, 103, 145, 59, 114, 130, 80, 141, 109, 108, 113, 118, 163,
            138, 92, 175, 142, 90, 148, 105, 125, 89, 116, 122, 62, 127, 97, 74, 83, 103, 138, 163,
            63, 166, 168, 62, 187, 131, 78, 144, 110, 88, 69, 89, 92, 48, 77, 100,
        ];
        let sharp = [
            0, 0, 0, 0, 81, 0, 97, 255, 0, 134, 0, 0, 171, 98, 49, 232, 250, 111, 255, 0, 255, 0,
            223, 255, 0, 255, 73, 77, 0, 244, 114, 240, 255, 176, 255, 94, 249, 20, 255, 255, 255,
            1, 0, 0, 255, 0, 13, 25, 80, 255, 0, 142, 0, 206, 129, 54, 62, 255, 255, 0, 255, 0,
            255, 0, 217, 252, 0, 255, 125, 108, 33, 80, 73, 111, 78, 134, 255, 0, 255, 0, 27, 255,
            255, 0, 0, 0, 49, 51, 90, 124,
        ];
        let pixel = |i: usize| [i * 37, i * 91 + 13, i * i * 5, i + 200].map(|v| (v % 256) as u8);
        let image = frame(6, 5, Pixels::Rgba8((0..30).flat_map(pixel).collect()));
        for (name, wanted) in [("Blur 3x3", blur), ("Sharpen 3x3", sharp)] {
            let made = filtered(&image, &known(name), &CancelToken::default()).unwrap();
            let Pixels::Rgba8(made) = made else { panic!() };
            for (i, p) in made.as_chunks::<4>().0.iter().enumerate() {
                assert_eq!(p[..3], wanted[i * 3..i * 3 + 3], "{name} {i}");
                assert_eq!(p[3], pixel(i)[3], "how opaque it is stays");
            }
        }
    }

    #[test]
    fn those_of_horos_are_all_there() {
        let all = Kernel::known();
        assert!(all.iter().all(|k| k.check().is_ok()));
        assert!(all.is_sorted_by(|a, b| a.name < b.name));
        assert_eq!(known("Basic Smooth 5x5").normalization, 60);
        assert_eq!(known("Basic Smooth 5x5").sum(), 60);
        assert_eq!(known("Gaussian blur").normalization, 52);
        assert_eq!(known("Highpass 5x5").sum(), -7);
        // Those with the sum 0 are not divided.
        assert_eq!(known("Laplacian").normalization, 0);
        assert_eq!(Kernel::sharpen().normalization, 8);
    }

    #[test]
    fn small_images_and_values_that_are_no_numbers() {
        let one = frame(1, 1, Pixels::Gray(vec![7.0].into()));
        let made = filtered(&one, &known("Gaussian blur"), &CancelToken::default()).unwrap();
        let Pixels::Gray(made) = made else { panic!() };
        assert!((made[0] - 7.0).abs() < 1e-5);
        let mut values = vec![1.0; 49];
        values[24] = f32::NAN;
        let image = frame(7, 7, Pixels::Gray(values.into()));
        let made = filtered(&image, &known("Lowpass"), &CancelToken::default()).unwrap();
        let Pixels::Gray(made) = made else { panic!() };
        assert_eq!(made.iter().filter(|v| v.is_nan()).count(), 9);
        let stop = CancelToken::default();
        stop.cancel();
        let stopped = filtered(&image, &known("Lowpass"), &stop);
        assert_eq!(stopped.err(), Some(LoadError::Cancelled));
    }

    #[test]
    fn own_ones_are_checked_and_can_change_their_size() {
        let mut own = Kernel::identity(3);
        assert!(own.check().is_err(), "no name");
        own.name = "Mine".into();
        assert_eq!(own.check(), Ok(()));
        let large = own.resized(5);
        assert_eq!((large.size, large.matrix[12], large.sum()), (5, 1, 1));
        assert_eq!(large.resized(3), own);
        own.matrix.pop();
        assert!(own.check().is_err());
        let text = serde_json::to_string(&large).unwrap();
        assert_eq!(serde_json::from_str::<Kernel>(&text).unwrap(), large);
    }
}
