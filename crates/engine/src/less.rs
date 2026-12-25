//! One series less another one of the same place, with and without contrast medium: what the
//! subtraction for lower limbs of Horos does, value by value.

use crate::source::{CancelToken, LoadError};

/// What Horos writes where the values are not between the limits: air.
pub const OUTSIDE: f32 = -1000.0;
/// What Horos adds to bone that is to be seen.
const BONE: f32 = 500.0;

/// Only what lies between these limits is left, both ends included. HU.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Of the series with contrast medium.
    pub image: [f32; 2],
    /// Of the one without.
    pub other: [f32; 2],
    pub difference: [f32; 2],
    /// Where nothing is left, values of the other series above this one stay, 500 higher.
    pub bone: Option<f32>,
}

impl Default for Limits {
    /// Those of Horos.
    fn default() -> Self {
        Self {
            image: [10.0, 500.0],
            other: [-30.0, 100.0],
            difference: [20.0, 500.0],
            bone: None,
        }
    }
}

impl Limits {
    /// When bone is to be seen for the first time.
    pub const BONE: f32 = 200.0;

    fn one(&self, image: f32, other: f32) -> f32 {
        let within = |v: f32, [least, most]: [f32; 2]| least <= v && v <= most;
        let left = image - other;
        if within(image, self.image) && within(other, self.other) && within(left, self.difference) {
            return left;
        }
        match self.bone {
            Some(least) if other > least => other + BONE,
            _ => OUTSIDE,
        }
    }

    pub fn text(&self) -> String {
        let one = |name: &str, [least, most]: [f32; 2]| format!("{name} {least} to {most}");
        let mut text = [
            one("image", self.image),
            one("other series", self.other),
            one("difference", self.difference),
        ]
        .join(", ");
        if let Some(least) = self.bone {
            text += &format!(", bone above {least} plus {BONE}");
        }
        text
    }
}

/// `image` less `other`, pixel by pixel. All differences without limits. Where one of them has
/// no value there is no result.
pub fn less_series(
    image: &[f32],
    other: &[f32],
    limits: Option<&Limits>,
    cancel: &CancelToken,
) -> Result<Vec<f32>, LoadError> {
    if image.len() != other.len() || image.is_empty() {
        return Err(LoadError::decode("The two images differ in size."));
    }
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(image.len())
        .map_err(|_| LoadError::decode("There is not enough free memory."))?;
    for (image, other) in image.chunks(1 << 16).zip(other.chunks(1 << 16)) {
        cancel.check()?;
        let pairs = image.iter().zip(other);
        out.extend(pairs.map(|(a, b)| match limits {
            _ if !(a.is_finite() && b.is_finite()) => f32::NAN,
            Some(limits) => limits.one(*a, *b),
            None => a - b,
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worked out by hand from the rule in LLSubtraction.m.
    #[test]
    fn values_as_horos_has_them() {
        // Vessel, its ends, soft tissue, bone, air, medium that is too dense, a hole.
        let image = [330.0, 20.0, 500.0, 60.0, 900.0, -990.0, 501.0, f32::NAN];
        let other = [40.0, 0.0, 0.0, 50.0, 850.0, -1000.0, 40.0, 40.0];
        let cancel = CancelToken::default();
        let less = |limits: Option<&Limits>| less_series(&image, &other, limits, &cancel).unwrap();
        let usual = Limits::default();
        let found = less(Some(&usual));
        let wanted = [290.0, 20.0, 500.0, -1000.0, -1000.0, -1000.0, -1000.0];
        assert_eq!(found[..7], wanted);
        assert!(found[7].is_nan());
        let with_bone = Limits {
            bone: Some(200.0),
            ..usual
        };
        let found = less(Some(&with_bone));
        assert_eq!(found[4], 1350.0);
        assert_eq!([found[0], found[3], found[6]], [290.0, -1000.0, -1000.0]);
        let all = [290.0, 20.0, 500.0, 10.0, 50.0, 10.0, 461.0];
        assert_eq!(less(None)[..7], all);
        assert!(less_series(&image, &other[1..], None, &cancel).is_err());
        assert_eq!(
            with_bone.text(),
            "image 10 to 500, other series -30 to 100, difference 20 to 500, bone above 200 \
             plus 500"
        );
    }
}
