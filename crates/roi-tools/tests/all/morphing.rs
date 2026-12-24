use crate::common::*;
use std::collections::BTreeSet;
use viewer_roi::{Mask, Spacing};
use viewer_roi_tools::morphology::{Operation, apply, fill_holes};
use viewer_roi_tools::*;

type Set = BTreeSet<(i64, i64)>;

/// By definition, in whole hundredths of a millimetre, so that nothing is rounded.
struct Reference {
    col: i64,
    row: i64,
    radius: i64,
    width: i64,
    height: i64,
}

impl Reference {
    fn frame(&self) -> impl Iterator<Item = (i64, i64)> + use<> {
        let (w, h) = (self.width, self.height);
        (0..h).flat_map(move |r| (0..w).map(move |c| (c, r)))
    }

    fn near(&self, p: (i64, i64), q: (i64, i64)) -> bool {
        let (x, y) = ((p.0 - q.0) * self.col, (p.1 - q.1) * self.row);
        x * x + y * y <= self.radius * self.radius
    }

    fn dilate(&self, set: &Set) -> Set {
        self.frame()
            .filter(|p| set.iter().any(|q| self.near(*p, *q)))
            .collect()
    }

    fn erode(&self, set: &Set) -> Set {
        let off: Vec<_> = self.frame().filter(|p| !set.contains(p)).collect();
        self.frame()
            .filter(|p| !off.iter().any(|q| self.near(*p, *q)))
            .collect()
    }
}

#[test]
fn all_operations_agree_with_the_definition() {
    for seed in 0..150 {
        let mut rng = Rng::new(seed + 1000);
        let pick = |rng: &mut Rng, of: &[i64]| of[rng.below(of.len())];
        let r = Reference {
            col: pick(&mut rng, &[30, 70, 100, 250]),
            row: pick(&mut rng, &[30, 70, 100, 250]),
            // Many of these are exactly a distance between two pixels.
            radius: pick(
                &mut rng,
                &[0, 29, 30, 100, 150, 210, 350, 500, 1000, 100_000],
            ),
            width: 1 + rng.below(26) as i64,
            height: 1 + rng.below(22) as i64,
        };
        let share = [0.03, 0.3, 0.7, 0.97][rng.below(4)];
        // Also pixels outside the image, which do not count.
        let (x, y) = (rng.below(5) as i32 - 2, rng.below(5) as i32 - 2);
        let (w, h) = (r.width as u32 + 2, r.height as u32 + 2);
        let data = (0..w * h)
            .map(|_| u8::from(rng.chance(share)) * 3)
            .collect();
        let mask = Mask::new(x, y, w, h, data).unwrap();
        let set: Set = r.frame().filter(|p| mask.contains(p.0, p.1)).collect();

        let mm = |v: i64| v as f64 / 100.0;
        let spacing = Spacing::millimetres(mm(r.col), mm(r.row)).unwrap();
        let info = image(1, r.width as u32, r.height as u32, spacing);
        let got = |op| {
            let out = apply(&mask, op, Radius::Millimetres(mm(r.radius)), &info).unwrap();
            assert!(out.data().len() <= (r.width * r.height) as usize);
            pixels(&out)
        };
        let opened = r.dilate(&r.erode(&set));
        let closed = r.erode(&r.dilate(&set));
        assert!(opened.is_subset(&set) && set.is_subset(&closed));
        assert_eq!(
            got(Operation::Dilate),
            r.dilate(&set),
            "dilate, seed {seed}"
        );
        assert_eq!(got(Operation::Erode), r.erode(&set), "erode, seed {seed}");
        assert_eq!(got(Operation::Open), opened, "open, seed {seed}");
        assert_eq!(got(Operation::Close), closed, "close, seed {seed}");
    }
}

#[test]
fn one_pixel_becomes_an_ellipse() {
    // 1 mm is two columns of 0.5 mm and one row of 1 mm.
    let info = image(1, 20, 20, Spacing::millimetres(0.5, 1.0).unwrap());
    let one = mask_of(&[(10, 10)].into(), 20, 20);
    let grown = |radius| pixels(&apply(&one, Operation::Dilate, radius, &info).unwrap());
    let expected = [
        (8, 10),
        (9, 10),
        (10, 10),
        (11, 10),
        (12, 10),
        (10, 9),
        (10, 11),
    ];
    assert_eq!(grown(Radius::Millimetres(1.0)), expected.into());
    let cross = [(9, 10), (10, 10), (11, 10), (10, 9), (10, 11)];
    assert_eq!(grown(Radius::Pixels(1.0)), cross.into());
    assert_eq!(grown(Radius::Millimetres(1e300)).len(), 400);
}

#[test]
fn holes_agree_with_repeated_relaxation() {
    for seed in 0..80 {
        let mut rng = Rng::new(seed + 77);
        let (w, h) = (1 + rng.below(16) as i64, 1 + rng.below(16) as i64);
        let share = [0.3, 0.55, 0.7][rng.below(3)];
        let frame = || (0..h).flat_map(move |r| (0..w).map(move |c| (c, r)));
        let set: Set = frame().filter(|_| rng.chance(share)).collect();
        // Background that reaches the outside, one more ring at a time.
        let mut outside = Set::new();
        loop {
            let next: Set = frame()
                .filter(|p| !set.contains(p))
                .filter(|&(c, r)| {
                    c == 0
                        || r == 0
                        || c == w - 1
                        || r == h - 1
                        || [(c - 1, r), (c + 1, r), (c, r - 1), (c, r + 1)]
                            .iter()
                            .any(|q| outside.contains(q))
                })
                .collect();
            if next == outside {
                break;
            }
            outside = next;
        }
        let expected: Set = frame().filter(|p| !outside.contains(p)).collect();
        let got = pixels(&fill_holes(&mask_of(&set, w as u32, h as u32)));
        assert_eq!(got, expected, "seed {seed}");
    }
    assert_eq!(fill_holes(&Mask::empty()), Mask::empty());
}

#[test]
fn refusals() {
    let one = mask_of(&[(1, 1)].into(), 4, 4);
    let info = image(1, 4, 4, Spacing::PIXELS);
    let run = |radius| apply(&one, Operation::Dilate, radius, &info).unwrap_err();
    assert_eq!(run(Radius::Millimetres(1.0)), Refusal::NoSpacing);
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(run(Radius::Pixels(bad)), Refusal::BadRadius);
    }
    let huge = image(1, u32::MAX, u32::MAX, Spacing::PIXELS);
    let result = apply(&one, Operation::Dilate, Radius::Pixels(1e12), &huge);
    assert_eq!(result, Err(Refusal::TooLarge));
}
