//! The range to show at first when the file names no window.

use crate::FrameHeader;

/// As Horos shows PET in SUV.
const SUV: [f64; 2] = [0.0, 6.0];
/// Of all values, at each end.
const STRAY: f64 = 0.001;
/// More are not looked at.
const LOOKED_AT: usize = 1 << 14;

/// PET with a known SUV starts from 0 to 6 SUV. Everything else starts with all its values,
/// unless a thousandth of them at each end take more than half of the range: then without
/// those, as a single hot voxel would make the rest black.
///
/// `range` is the smallest and largest of `values`; the result is in their unit.
pub fn usual_range(
    values: &[f32],
    range: [f32; 2],
    modality: Option<&str>,
    suv_factor: Option<f64>,
) -> [f64; 2] {
    let suv = suv_factor.filter(|f| modality == Some("PT") && f.is_finite() && *f > 0.0);
    if let Some(factor) = suv {
        return SUV.map(|v| v / factor);
    }
    let all = range.map(f64::from);
    // Odd, so that it does not always meet the same columns.
    let step = (values.len() / LOOKED_AT) | 1;
    let mut some = Vec::with_capacity(values.len().div_ceil(step));
    let finite = values.iter().step_by(step).filter(|v| v.is_finite());
    some.extend(finite.copied());
    let stray = (some.len() as f64 * STRAY).ceil() as usize;
    if some.len() < 2 * stray + 2 {
        return all;
    }
    let last = some.len() - 1 - stray;
    let high = *some.select_nth_unstable_by(last, f32::total_cmp).1;
    let low = *some[..last].select_nth_unstable_by(stray, f32::total_cmp).1;
    let most = [low, high].map(f64::from);
    let width = |[a, b]: [f64; 2]| b - a;
    if width(most) > 0.0 && width(all) > 2.0 * width(most) {
        most
    } else {
        all
    }
}

pub(crate) fn of_frame(values: &[f32], range: [f32; 2], header: &FrameHeader) -> [f64; 2] {
    let modality = header.file.modality.as_deref();
    usual_range(values, range, modality, header.suv_factor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_hot_value_does_not_set_the_range() {
        let mut values: Vec<f32> = (0..4000).map(|i| (i % 100) as f32).collect();
        assert_eq!(usual_range(&values, [0.0, 99.0], None, None), [0.0, 99.0]);
        values[1234] = 50_000.0;
        let range = usual_range(&values, [0.0, 50_000.0], None, None);
        assert_eq!(range, [0.0, 99.0]);
        // PET does not depend on its values at all.
        let of = |factor| usual_range(&values, [0.0, 50_000.0], Some("PT"), factor);
        assert_eq!(of(Some(0.001)), [0.0, 6000.0]);
        assert_eq!(of(Some(1.0)), [0.0, 6.0]);
        assert_eq!(of(None), [0.0, 99.0]);
    }

    #[test]
    fn a_small_thing_on_even_ground_stays_visible() {
        let mut values = vec![0.0; 4000];
        values[7] = 900.0;
        assert_eq!(usual_range(&values, [0.0, 900.0], None, None), [0.0, 900.0]);
        let few = [0.0, 1.0, 900.0];
        assert_eq!(usual_range(&few, [0.0, 900.0], None, None), [0.0, 900.0]);
        assert_eq!(usual_range(&[], [0.0, 0.0], None, None), [0.0, 0.0]);
    }
}
