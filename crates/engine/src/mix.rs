//! Two series of the same place in one image: multiplied by each other, or one of them as a
//! colour of the other one. What dragging a series onto another one can do in Horos.

use crate::source::{CancelToken, LoadError};
use viewer_types::Window;

/// One of the three colours of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Red,
    Green,
    Blue,
}

impl Primary {
    pub const ALL: [Self; 3] = [Self::Red, Self::Green, Self::Blue];

    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "red",
            Self::Green => "green",
            Self::Blue => "blue",
        }
    }
}

/// From values to 256 steps of light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    pub window: Window,
    /// Large values are dark.
    pub inverted: bool,
}

impl Steps {
    /// Dark where there is no value.
    fn of(&self, value: f32) -> u8 {
        if value.is_nan() {
            return 0;
        }
        let low = self.window.center - self.window.width / 2.0;
        let part = (f64::from(value) - low) / self.window.width.max(f64::MIN_POSITIVE);
        let part = part.clamp(0.0, 1.0);
        let part = if self.inverted { 1.0 - part } else { part };
        (part * 255.0).round() as u8
    }
}

fn check(image: &[f32], other: &[f32]) -> Result<(), LoadError> {
    if image.len() != other.len() || image.is_empty() {
        return Err(LoadError::decode("The two images differ in size."));
    }
    Ok(())
}

fn room<T>(length: usize) -> Result<Vec<T>, LoadError> {
    let mut out = Vec::new();
    out.try_reserve_exact(length)
        .map_err(|_| LoadError::decode("There is not enough free memory."))?;
    Ok(out)
}

/// `image` times `other`, pixel by pixel. Where one of them has no value there is no result,
/// and neither where it is too large for one.
pub fn times_series(
    image: &[f32],
    other: &[f32],
    cancel: &CancelToken,
) -> Result<Vec<f32>, LoadError> {
    check(image, other)?;
    let mut out = room(image.len())?;
    for (image, other) in image.chunks(1 << 16).zip(other.chunks(1 << 16)) {
        cancel.check()?;
        let products = image.iter().zip(other).map(|(a, b)| a * b);
        out.extend(products.map(|v| if v.is_finite() { v } else { f32::NAN }));
    }
    Ok(out)
}

/// `image` in grey with `other` in the place of one of its colours: red, green, blue and 255
/// for each pixel. Without a value of the other series that colour is dark.
pub fn series_as_colour(
    image: (&[f32], Steps),
    other: (&[f32], Steps),
    colour: Primary,
    cancel: &CancelToken,
) -> Result<Vec<u8>, LoadError> {
    check(image.0, other.0)?;
    let mut out = room(image.0.len().saturating_mul(4))?;
    let at = colour as usize;
    for (a, b) in image.0.chunks(1 << 16).zip(other.0.chunks(1 << 16)) {
        cancel.check()?;
        for (a, b) in a.iter().zip(b) {
            let grey = image.1.of(*a);
            let mut pixel = [grey, grey, grey, 255];
            pixel[at] = other.1.of(*b);
            out.extend_from_slice(&pixel);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn products_of_values() {
        let cancel = CancelToken::default();
        let image = [2.0, -3.0, 0.5, f32::NAN, 1e30];
        let other = [4.0, 5.0, 0.5, 1.0, 1e30];
        let found = times_series(&image, &other, &cancel).unwrap();
        assert_eq!(found[..3], [8.0, -15.0, 0.25]);
        assert!(found[3].is_nan() && found[4].is_nan());
        assert!(times_series(&image, &other[1..], &cancel).is_err());
    }

    /// Worked out by hand: a window of 0 to 100 and one of 0 to 10.
    #[test]
    fn a_series_takes_the_place_of_one_colour() {
        let steps = |width: f64, inverted| Steps {
            window: Window {
                center: width / 2.0,
                width,
            },
            inverted,
        };
        let cancel = CancelToken::default();
        let image = [0.0, 20.0, 100.0, 300.0, f32::NAN];
        let other = [10.0, 2.0, f32::NAN, -4.0, 5.0];
        let mix = |colour, inverted| {
            let image = (&image[..], steps(100.0, false));
            let other = (&other[..], steps(10.0, inverted));
            series_as_colour(image, other, colour, &cancel).unwrap()
        };
        let red = mix(Primary::Red, false);
        let wanted = [
            [255, 0, 0, 255],
            [51, 51, 51, 255],
            [0, 255, 255, 255],
            [0, 255, 255, 255],
            [128, 0, 0, 255],
        ];
        assert_eq!(red, wanted.as_flattened());
        assert_eq!(mix(Primary::Green, false)[..4], [0, 255, 0, 255]);
        assert_eq!(mix(Primary::Blue, false)[..4], [0, 0, 255, 255]);
        let inverted = mix(Primary::Red, true);
        assert_eq!(inverted[..8], [0, 0, 0, 255, 204, 51, 51, 255]);
        // No value is no light, inverted or not.
        assert_eq!(inverted[8], 0);
    }
}
