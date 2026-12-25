//! What a plug-in is told, as JSON. The values of the images are read one image at a time.

use crate::Values;
use serde::Serialize;
use viewer_types::{PlaneGeometry, Vec3, Window, dot};

/// Everything but the values of the images.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Input {
    pub interface: u32,
    /// Only one image is wanted, to look at it.
    pub preview: bool,
    pub parameters: Values,
    /// In the order of the series. For a study, all of its series one after the other.
    pub images: Vec<ImageInfo>,
    pub series: Vec<SeriesInfo>,
    /// The image that is shown, as a place in `images`.
    pub current: Option<usize>,
    /// The images to write, from the first up to but without the second.
    pub write: [usize; 2],
    /// When the images are one volume.
    pub volume: Option<VolumeInfo>,
    pub rois: Vec<RoiInfo>,
    /// Only when the plug-in asks for it and the user has allowed it.
    pub patient: Option<Patient>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImageInfo {
    /// A place in `series`.
    pub series: usize,
    pub number: Option<i32>,
    pub columns: u32,
    pub rows: u32,
    /// Has no single values, and cannot be read.
    pub colour: bool,
    /// Of the values, such as HU, SUV or Bq/ml. Empty when it is not known.
    pub unit: String,
    /// Between columns, and between rows, in mm.
    pub spacing: Option<[f64; 2]>,
    /// The user has calibrated the spacing: it is not that of the file, and there is no
    /// position. Not in the first programs with this interface, as the next one.
    pub size_by_hand: bool,
    /// The user has changed pixel values.
    pub values_by_hand: bool,
    /// The sides of the body are guessed, as with images made of raw data: the position and
    /// the directions are right between the images only. Not in the first programs either.
    pub sides_unknown: bool,
    /// The centre of the first pixel, in mm to the left, to the back and to the head.
    pub position: Option<Vec3>,
    pub directions: Option<Direction>,
    pub window: Option<[f64; 2]>,
}

/// Where the next column and the next row are.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Direction {
    pub columns: Vec3,
    pub rows: Vec3,
}

impl ImageInfo {
    pub fn place(&mut self, plane: Option<PlaneGeometry>, window: Option<Window>) {
        self.position = plane.map(|p| p.origin);
        self.directions = plane.map(|p| Direction {
            columns: p.row_dir,
            rows: p.col_dir,
        });
        self.window = window.map(|w| [w.center, w.width]);
        if let Some(p) = plane {
            self.spacing = Some([p.col_spacing, p.row_spacing]);
        }
    }

    fn values(&self) -> usize {
        self.columns as usize * self.rows as usize
    }

    /// How many values reading it gives.
    pub(crate) fn count(&self) -> usize {
        if self.colour { 0 } else { self.values() }
    }

    pub(crate) fn pixels(&self) -> usize {
        self.values()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SeriesInfo {
    pub number: Option<i32>,
    pub modality: String,
    pub description: String,
    pub images: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RoiInfo {
    /// A place in `images`.
    pub image: usize,
    pub name: String,
    /// As in what a plug-in gives back, such as `polygon` or `mask`.
    pub kind: &'static str,
    pub selected: bool,
    /// It has a mask of pixels.
    pub area: bool,
    /// Columns and rows of the points that make it.
    pub points: Vec<[f64; 2]>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Patient {
    pub name: String,
    pub id: String,
    /// `YYYYMMDD`
    pub born: String,
    pub sex: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VolumeInfo {
    /// Places in `images`, in the direction of the normal.
    pub order: Vec<usize>,
    /// Between the centres of neighbours, in mm.
    pub distance: f64,
}

impl VolumeInfo {
    /// When all images are of one size, parallel, exactly above each other and evenly apart.
    pub fn of(images: &[ImageInfo]) -> Option<Self> {
        let first = images.first()?;
        let (origin, d) = (first.position?, first.directions?);
        let normal = viewer_types::cross(d.columns, d.rows);
        let spacing = first.spacing?;
        let mut order = Vec::with_capacity(images.len());
        for (n, image) in images.iter().enumerate() {
            let (p, e) = (image.position?, image.directions?);
            let step = [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
            let s = image.spacing?;
            let near = |a: f64, b: f64| (a - b).abs() <= 1e-3 * b.abs();
            let same = (image.columns, image.rows) == (first.columns, first.rows)
                && near(s[0], spacing[0])
                && near(s[1], spacing[1])
                && dot(e.columns, d.columns) > 0.9999
                && dot(e.rows, d.rows) > 0.9999;
            let shift = dot(step, d.columns).abs().max(dot(step, d.rows).abs());
            if !same || image.colour || shift > 0.01 * spacing[0].max(spacing[1]) {
                return None;
            }
            order.push((dot(step, normal), n));
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let steps = order.len().checked_sub(1).filter(|n| *n > 0)?;
        let distance = (order[steps].0 - order[0].0) / steps as f64;
        let even = |w: &[(f64, usize)]| (w[1].0 - w[0].0 - distance).abs() <= 0.02 * distance;
        (distance > 1e-3 && order.windows(2).all(even)).then(|| Self {
            order: order.into_iter().map(|o| o.1).collect(),
            distance,
        })
    }
}

/// How a word may have been written: small letters without marks, with `ae` for `ä` and with `a`.
fn plain(word: &str) -> [String; 2] {
    let one = |long: bool| {
        let mut out = String::new();
        for c in word.chars().flat_map(char::to_lowercase) {
            let base = match c {
                'ä' | 'æ' if long => "ae",
                'ö' | 'ø' | 'œ' if long => "oe",
                'ü' if long => "ue",
                'å' if long => "aa",
                'à'..='å' | 'æ' | 'ā' | 'ă' | 'ą' => "a",
                'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => "c",
                'ď' | 'đ' | 'ð' => "d",
                'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => "e",
                'ĝ' | 'ğ' | 'ġ' | 'ģ' => "g",
                'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => "i",
                'ĺ' | 'ļ' | 'ľ' | 'ł' => "l",
                'ñ' | 'ń' | 'ņ' | 'ň' => "n",
                'ò'..='ö' | 'ø' | 'œ' | 'ō' | 'ŏ' | 'ő' => "o",
                'ŕ' | 'ŗ' | 'ř' => "r",
                'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => "s",
                'ß' => "ss",
                'ţ' | 'ť' | 'ț' => "t",
                'ù'..='ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => "u",
                'ý' | 'ÿ' => "y",
                'ź' | 'ż' | 'ž' => "z",
                // A mark that stands alone behind its letter.
                '\u{300}'..='\u{36f}' => "",
                c => {
                    out.push(c);
                    continue;
                }
            };
            out.push_str(base);
        }
        out
    };
    [one(false), one(true)]
}

/// One letter more, less or another one, or two that have changed places.
fn is_near(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    // Short words, and numbers, are too often near each other.
    let long = |w: &[char]| w.len() >= 5 && w.iter().all(|c| c.is_alphabetic());
    if !long(&a) || !long(&b) || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let same = a.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let (x, y) = (&a[same..], &b[same..]);
    let turned = x.len() >= 2 && y.len() >= 2 && (x[0], x[1]) == (y[1], y[0]) && x[2..] == y[2..];
    let next = |v: &[char]| v.get(1..).unwrap_or_default().to_vec();
    turned || next(x) == next(y) || next(x) == y || x == next(y)
}

/// Whether these numbers, as they stand, are this day, in any usual order.
fn is_day(parts: [&str; 3], day: [u32; 3]) -> bool {
    let [y, m, d] = day;
    let Ok(parts) = parts
        .map(str::parse::<u32>)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
    else {
        return false;
    };
    let is_year = |v: u32| v == y || v == y % 100;
    is_year(parts[0]) && parts[1..] == [m, d]
        || is_year(parts[2]) && (parts[..2] == [m, d] || parts[..2] == [d, m])
}

/// The day of a birth in the numbers of a text, with stars in its place.
fn without_days(text: &str, days: &[[u32; 3]]) -> String {
    // Numbers, and what is between them.
    let mut parts: Vec<(bool, String)> = Vec::new();
    for c in text.chars() {
        let digit = c.is_ascii_digit();
        match parts.last_mut() {
            Some((d, part)) if *d == digit => part.push(c),
            _ => parts.push((digit, c.into())),
        }
    }
    let is_gap = |t: &str| t.chars().count() <= 3 && !t.chars().any(char::is_alphabetic);
    for n in 0..parts.len() {
        if !parts[n].0 {
            continue;
        }
        let one = parts[n].1.clone();
        let written = |[y, m, d]: &[u32; 3]| {
            let (long, short) = (format!("{y:04}"), format!("{:02}", y % 100));
            let (m, d) = (format!("{m:02}"), format!("{d:02}"));
            let has = |y: &str| {
                [
                    format!("{y}{m}{d}"),
                    format!("{d}{m}{y}"),
                    format!("{m}{d}{y}"),
                ]
            };
            has(&long).iter().any(|w| one.contains(w)) || has(&short).contains(&one)
        };
        if days.iter().any(written) {
            parts[n].1 = "*".into();
            continue;
        }
        if n + 4 < parts.len() && is_gap(&parts[n + 1].1) && is_gap(&parts[n + 3].1) {
            let numbers = [n, n + 2, n + 4].map(|n| parts[n].1.as_str());
            if days.iter().any(|day| is_day(numbers, *day)) {
                for n in [n, n + 2, n + 4] {
                    parts[n].1 = "*".into();
                }
            }
        }
    }
    parts.into_iter().map(|p| p.1).collect()
}

/// Takes what says whose images these are out of a text that somebody has typed: `known` are
/// names and numbers, and `born` the days of birth as `YYYYMMDD`. Names are also found without
/// their marks, and with one wrong letter.
pub fn scrub(text: &str, known: &[&str], born: &[&str]) -> String {
    let day = |t: &&str| {
        let number = |from: usize, to: usize| t.get(from..to)?.parse().ok();
        let digits = t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit());
        digits.then_some([number(0, 4)?, number(4, 6)?, number(6, 8)?])
    };
    let days: Vec<[u32; 3]> = born.iter().filter_map(day).collect();
    let text = without_days(text, &days);
    // Also a mark that stands behind its letter.
    let in_word = |c: char| c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c);
    let words = |t: &str| {
        let words = t.split(|c: char| !in_word(c));
        words
            .filter(|w| w.chars().count() > 1)
            .flat_map(plain)
            .collect::<Vec<_>>()
    };
    let mut known: Vec<String> = known.iter().flat_map(|p| words(p)).collect();
    known.sort();
    known.dedup();
    let mut out = String::new();
    let mut word = String::new();
    let end = |word: &mut String, out: &mut String| {
        let low = plain(word);
        // Also when somebody has written both names, or a number, without a space between.
        let is_in = |k: &String, w: &String| {
            w == k || k.chars().count() > 3 && w.contains(k.as_str()) || is_near(w, k)
        };
        let found = |k: &String| low.iter().any(|w| is_in(k, w));
        match known.iter().any(found) {
            true => out.push('*'),
            false => out.push_str(word),
        }
        word.clear();
    };
    for c in text.chars() {
        if in_word(c) {
            word.push(c);
        } else {
            end(&mut word, &mut out);
            out.push(c);
        }
    }
    end(&mut word, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(z: f64) -> ImageInfo {
        let mut image = ImageInfo {
            columns: 4,
            rows: 3,
            ..Default::default()
        };
        let plane = PlaneGeometry {
            origin: [-10.0, 5.0, z],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.5,
        };
        image.place(Some(plane), None);
        image
    }

    #[test]
    fn a_volume_is_ordered_by_position_and_even() {
        let images = [slice(10.0), slice(5.0), slice(7.5)];
        let volume = VolumeInfo::of(&images).unwrap();
        assert_eq!(volume.order, [1, 2, 0]);
        assert_eq!(volume.distance, 2.5);
        assert_eq!(VolumeInfo::of(&[slice(0.0), slice(1.0), slice(3.0)]), None);
        assert_eq!(VolumeInfo::of(&[slice(0.0), slice(0.0)]), None);
        assert_eq!(VolumeInfo::of(&[slice(0.0)]), None);
        let mut other = slice(1.0);
        other.columns = 5;
        assert_eq!(VolumeInfo::of(&[slice(0.0), other]), None);
        // As with a tilted gantry.
        let mut shifted = slice(1.0);
        shifted.position = Some([-10.0, 5.3, 1.0]);
        assert_eq!(VolumeInfo::of(&[slice(0.0), shifted]), None);
    }

    #[test]
    fn names_do_not_reach_a_plug_in_in_other_texts() {
        let patient = ["Example^Maria Li", "EX-20418"];
        let scrub = |t: &str| scrub(t, &patient, &["19600317"]);
        assert_eq!(scrub("Lesion MARIA, liver"), "Lesion *, liver");
        assert_eq!(scrub("Li 3"), "* 3");
        assert_eq!(scrub("ExampleMaria"), "*");
        assert_eq!(scrub("20418/b"), "*/b");
        assert_eq!(scrub("Axial 1.25"), "Axial 1.25");
        assert_eq!(super::scrub("Axial", &["", "^"], &["", "x"]), "Axial");
        // One wrong letter.
        for near in ["Exampel", "Exmple", "Examplee", "Ezample"] {
            assert_eq!(scrub(near), "*", "{near}");
        }
        assert_eq!(scrub("Examination samples"), "Examination samples");
        // The day of birth, however it is written.
        for day in [
            "19600317",
            "17031960",
            "03171960",
            "170360",
            "600317",
            "x19600317001",
        ] {
            assert!(!scrub(day).contains("60"), "{day}: {}", scrub(day));
        }
        for day in [
            "17.03.1960",
            "17.3.60",
            "3/17/1960",
            "1960-03-17",
            "17 / 3 / 1960",
        ] {
            let text = scrub(&format!("born {day}, liver"));
            assert!(!text.contains(|c: char| c.is_ascii_digit()), "{text}");
            assert!(text.ends_with(", liver"), "{text}");
        }
        assert_eq!(scrub("17.03.2020 1960"), "17.03.2020 1960");
        // Other ways to write a letter.
        let name = |t| super::scrub(t, &["Müßner^Zoë"], &[]);
        for same in [
            "Müßner",
            "Muessner",
            "MUSSNER",
            "Mu\u{308}ssner",
            "Zoe",
            "ZOË",
        ] {
            assert_eq!(name(same), "*", "{same}");
        }
    }
}
