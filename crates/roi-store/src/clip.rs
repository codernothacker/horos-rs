/// Moves what lies outside `0..=width` and `0..=height` onto the border. Points are
/// added where the line crosses the border, so what is inside does not change and a
/// closed line still encloses exactly the part of its area that is inside.
/// `None` if nothing is outside.
pub(crate) fn clip(line: &[[f64; 2]], size: [f64; 2]) -> Option<Vec<[f64; 2]>> {
    let clamp = |p: [f64; 2]| [p[0].clamp(0.0, size[0]), p[1].clamp(0.0, size[1])];
    if line.iter().all(|&p| clamp(p) == p) {
        return None;
    }
    let mut out: Vec<[f64; 2]> = vec![clamp(*line.first()?)];
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut crossings: Vec<f64> = (0..2)
            .flat_map(|i| [0.0, size[i]].map(|edge| (edge - a[i]) / (b[i] - a[i])))
            .filter(|t| *t > 0.0 && *t < 1.0)
            .collect();
        crossings.sort_by(f64::total_cmp);
        let at = |t: f64| [0, 1].map(|i| a[i] + t * (b[i] - a[i]));
        for p in crossings.into_iter().map(at).chain([b]) {
            let p = clamp(p);
            if out.last() != Some(&p) {
                out.push(p);
            }
        }
    }
    // A line that lies outside as a whole still needs two ends.
    if let (&[only], [_, _, ..]) = (out.as_slice(), line) {
        out.push(only);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::clip;

    #[test]
    fn inside_is_untouched() {
        assert_eq!(clip(&[[0.0, 0.0], [10.0, 5.0]], [10.0, 5.0]), None);
        assert_eq!(clip(&[], [10.0, 5.0]), None);
    }

    #[test]
    fn a_corner_is_cut_exactly() {
        // Triangle with one corner left of the image.
        let line = [[-2.0, 2.0], [2.0, 0.0], [2.0, 4.0], [-2.0, 2.0]];
        let out = clip(&line, [10.0, 10.0]).unwrap();
        let expected = [
            [0.0, 2.0],
            [0.0, 1.0],
            [2.0, 0.0],
            [2.0, 4.0],
            [0.0, 3.0],
            [0.0, 2.0],
        ];
        assert_eq!(out, expected);
    }

    #[test]
    fn all_outside() {
        let out = clip(&[[-5.0, -5.0], [-4.0, -9.0]], [10.0, 10.0]).unwrap();
        assert_eq!(out, [[0.0, 0.0]; 2]);
        assert_eq!(clip(&[[-5.0, 3.0]], [10.0, 10.0]).unwrap(), [[0.0, 3.0]]);
    }
}
