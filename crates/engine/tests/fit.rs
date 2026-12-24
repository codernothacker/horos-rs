//! Which corner lines are left out in small tiles.

use viewer_engine::*;

const NAME: &str = "Example-Wolfeschlegelstein, Maximiliane Alexandra Theodora";
const GAP: f64 = 4.0;

/// Letters as wide as in a usual font of this size.
fn width(text: &str, size: f64) -> f64 {
    text.chars().count() as f64 * size * 0.55
}

struct Case {
    side: f64,
    size: f64,
    lines: [Vec<FitLine>; 4],
    letters: Vec<Rect>,
}

impl Case {
    fn new(side: f64) -> Self {
        let size = if side < 300.0 { 10.5 } else { 12.0 };
        let line = |(text, rank): &(&str, u8)| FitLine {
            text: (*text).into(),
            rank: *rank,
            size: [width(text, size), size + 3.0],
        };
        let corner = |lines: &[(&str, u8)]| lines.iter().map(line).collect();
        let inner = side - 12.0;
        let (w, h) = (24.0, 15.0);
        let letter = |x, y| Rect {
            x,
            y,
            width: w,
            height: h,
        };
        let middle = |length: f64| 6.0 + (inner - length) / 2.0;
        Self {
            side,
            size,
            lines: [
                corner(&[
                    ("Thorax and abdomen with contrast, three phases", 6),
                    ("2026-04-01 10:15", 2),
                    ("CT Se: 3 Arterial phase, soft tissue, thin slices", 3),
                ]),
                corner(&[
                    (NAME, 0),
                    ("A-VERY-LONG-PATIENT-NUMBER-000123456", 1),
                    ("1970-01-01 F", 4),
                    ("ACC-2026-000123", 8),
                ]),
                corner(&[
                    ("512 x 512", 9),
                    ("Zoom: 38%", 7),
                    ("Im: 1234/2048", 0),
                    ("WL: -1024 WW: 4096", 0),
                ]),
                corner(&[
                    ("Thickness: 0.63 mm", 6),
                    ("Location: -1234.50 mm", 3),
                    ("10 cm", 5),
                ]),
            ],
            letters: vec![
                letter(6.0, middle(h)),
                letter(6.0 + inner - w, middle(h)),
                letter(middle(w), 6.0),
                letter(middle(w), 6.0 + inner - h),
            ],
        }
    }

    fn fit(&self) -> Vec<Fitted> {
        let area = Rect {
            x: 6.0,
            y: 6.0,
            width: self.side - 12.0,
            height: self.side - 12.0,
        };
        fit_text(area, &self.lines, &self.letters, GAP, |t| {
            width(t, self.size)
        })
    }
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    let cut = |a0: f64, a1: f64, b0: f64, b1: f64| a1.min(b1) - a0.max(b0) > 1e-6;
    cut(a.x, a.x + a.width, b.x, b.x + b.width) && cut(a.y, a.y + a.height, b.y, b.y + b.height)
}

#[test]
fn nothing_meets_and_what_matters_stays() {
    let mut shown = Vec::new();
    for side in [150.0, 250.0, 400.0, 1200.0] {
        let case = Case::new(side);
        let fitted = case.fit();
        for (i, a) in fitted.iter().enumerate() {
            let r = &a.rect;
            assert!(r.x >= 5.9 && r.x + r.width <= side - 5.9, "{side}: {a:?}");
            assert!(r.y >= 5.9 && r.y + r.height <= side - 5.9, "{side}: {a:?}");
            assert!(case.letters.iter().all(|l| !overlap(r, l)), "{side}: {a:?}");
            for b in &fitted[i + 1..] {
                assert!(!overlap(r, &b.rect), "{side}: {a:?} {b:?}");
            }
        }
        let has = |text: &str| fitted.iter().any(|f| f.text == text);
        assert!(has("Im: 1234/2048") && has("WL: -1024 WW: 4096"), "{side}");
        let name = fitted
            .iter()
            .find(|f| f.corner == Corner::TopRight && f.index == 0)
            .unwrap();
        let start = name.text.trim_end_matches('…');
        assert!(
            NAME.starts_with(start) && start.len() >= 15,
            "{side}: {}",
            name.text
        );
        // The whole name wherever it has room.
        assert_eq!(name.text == NAME, width(NAME, case.size) <= side - 12.0);
        shown.push(fitted.len());
    }
    // More room shows more, and everything is there in the end.
    assert!(shown.is_sorted(), "{shown:?}");
    assert_eq!(shown[3], 14);
}

#[test]
fn the_least_important_goes_first() {
    let line = |text: &str, rank| FitLine {
        text: text.into(),
        rank,
        size: [60.0, 10.0],
    };
    let area = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 40.0,
    };
    let lines = [
        vec![line("a", 5), line("b", 2)],
        vec![line("name", 0), line("id", 1)],
        vec![line("size", 9), line("window", 0)],
        vec![],
    ];
    // "b" loses against "id"; "a" moves away before that because it meets the name.
    let texts = |lines: &[Vec<FitLine>; 4]| -> Vec<String> {
        let fitted = fit_text(area, lines, &[], 2.0, |t| t.len() as f64);
        fitted.into_iter().map(|f| f.text).collect()
    };
    assert_eq!(texts(&lines), ["name", "id", "window", "size"]);
    // Lines without a conflict stay in their order, and the corners in theirs.
    let alone = [vec![line("a", 5), line("b", 2)], vec![], vec![], vec![]];
    assert_eq!(texts(&alone), ["a", "b"]);
}

#[test]
fn lines_that_must_stay_step_aside() {
    let area = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    let letter = Rect {
        x: 40.0,
        y: 0.0,
        width: 20.0,
        height: 12.0,
    };
    let below = Rect { y: 88.0, ..letter };
    let line = |text: &str, rank, w| FitLine {
        text: text.into(),
        rank,
        size: [w, 10.0],
    };
    let lines = [
        vec![line("optional", 3, 50.0)],
        vec![line("name", 0, 80.0), line("id", 1, 30.0)],
        vec![line("image", 0, 30.0), line("window", 0, 70.0)],
        vec![],
    ];
    let fitted = fit_text(area, &lines, &[letter, below], 3.0, |t| {
        t.len() as f64 * 10.0
    });
    let y = |text: &str| fitted.iter().find(|f| f.text == text).map(|f| f.rect.y);
    assert_eq!(y("optional"), None);
    assert_eq!(y("name"), Some(12.0));
    assert_eq!(y("id"), Some(22.0));
    // From the bottom: the window above the letter, the image above the window.
    assert_eq!(y("window"), Some(78.0));
    assert_eq!(y("image"), Some(68.0));
    // Something beside the middle: a line is not shown on its other side.
    let ruler = Rect {
        x: 0.0,
        y: 30.0,
        width: 10.0,
        height: 55.0,
    };
    let lines = [
        vec![line("size", 9, 30.0), line("window", 0, 30.0)],
        vec![],
        vec![line("zoom", 7, 30.0), line("image", 0, 30.0)],
        vec![],
    ];
    let fitted = fit_text(area, &lines, &[ruler], 3.0, |t| t.len() as f64 * 10.0);
    let shown: Vec<_> = fitted.iter().map(|f| (f.text.as_str(), f.rect.y)).collect();
    assert_eq!(shown, [("size", 0.0), ("window", 10.0), ("image", 90.0)]);
    // Too wide even alone: the beginning stays.
    let lines = [
        vec![],
        vec![line("0123456789abc", 0, 130.0)],
        vec![],
        vec![],
    ];
    let fitted = fit_text(area, &lines, &[], 3.0, |t| t.chars().count() as f64 * 10.0);
    assert_eq!(fitted[0].text, "012345678…");
    assert_eq!(fitted[0].rect.x, 0.0);
}
