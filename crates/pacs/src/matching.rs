//! Whether a value is what another node searches for (PS3.4 C.2.2.2).
//!
//! As in Horos, case and accents do not matter in texts.

use dicom_core::VR;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Without case, accents and width.
fn plain(text: &str) -> Vec<char> {
    let chars = text.nfkd().filter(|c| !is_combining_mark(*c));
    chars.flat_map(char::to_lowercase).collect()
}

/// `*` is any text and `?` one sign.
fn like(pattern: &str, text: &str) -> bool {
    let (p, t) = (plain(pattern), plain(text));
    // Goes back to the last `*` only, so it takes at most the product of the lengths.
    let (mut i, mut j) = (0, 0);
    let mut star = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            (i, j) = (i + 1, j + 1);
        } else if let Some((s, from)) = star {
            star = Some((s, from + 1));
            (i, j) = (s + 1, from + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The pieces without wildcards, for a search of the library that finds at least all of it.
pub(crate) fn pieces(pattern: &str) -> String {
    let words = pattern.split(['*', '?', '^', '=']);
    words.collect::<Vec<_>>().join(" ")
}

/// The ends of a range of days or times, with only the digits. `None` when it is none.
pub(crate) fn range(vr: VR, text: &str) -> Option<(String, String)> {
    let end = |text: &str| {
        // The fraction of a second is not kept here, and the signs are from before DICOM 3.
        let text = text.trim().split('.');
        let text: Vec<&str> = match vr {
            VR::DA => text.collect(),
            _ => text.take(1).collect(),
        };
        let digits = text.concat().replace(':', "");
        let fits = matches!(
            (vr, digits.len()),
            (_, 0) | (VR::DA, 8) | (VR::TM, 2 | 4 | 6)
        );
        (fits && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
    };
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    let (from, to) = (end(from)?, end(to)?);
    (!from.is_empty() || !to.is_empty()).then_some((from, to))
}

/// Whether the search can be understood.
pub(crate) fn is_sound(vr: VR, wanted: &str) -> bool {
    match vr {
        VR::DA | VR::TM => is_open(wanted) || range(vr, wanted).is_some(),
        _ => true,
    }
}

/// Asks for nothing in particular.
pub(crate) fn is_open(wanted: &str) -> bool {
    wanted.chars().all(|c| c == '*' || c.is_whitespace())
}

/// `values` are all those of one attribute; one that fits is enough.
pub(crate) fn matches(vr: VR, wanted: &str, values: &[String]) -> bool {
    if is_open(wanted) {
        return true;
    }
    let any = |fits: &dyn Fn(&str) -> bool| values.iter().any(|v| !v.is_empty() && fits(v.trim()));
    match vr {
        VR::UI => any(&|v| wanted.split('\\').any(|w| w.trim() == v)),
        VR::CS => any(&|v| wanted.split('\\').any(|w| like(w.trim(), v))),
        VR::DA | VR::TM => range(vr, wanted).is_some_and(|(from, to)| {
            // What the end does not say, such as the seconds, is included.
            any(&|v| {
                v >= from.as_str() && (to.is_empty() || v <= to.as_str() || v.starts_with(&to))
            })
        }),
        VR::IS => match wanted.trim().parse::<i64>() {
            Ok(wanted) => any(&|v| v.parse() == Ok(wanted)),
            Err(_) => any(&|v| like(wanted.trim(), v)),
        },
        VR::PN => {
            let end = |t: &str| t.trim_end_matches(['^', '=', ' ']).to_owned();
            let wanted = end(wanted.trim());
            // Letters, ideograms and sounds of one name, any of which may be searched for.
            any(&|v| like(&wanted, &end(v)) || v.split('=').any(|g| like(&wanted, &end(g))))
        }
        _ => any(&|v| like(wanted.trim(), v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(vr: VR, wanted: &str, value: &str, fits: bool) {
        let found = matches(vr, wanted, &[value.to_owned()]);
        assert_eq!(found, fits, "{vr:?} {wanted:?} {value:?}");
    }

    #[test]
    fn texts() {
        for (wanted, value, fits) in [
            ("", "Test^A", true),
            ("*", "", true),
            ("TEST^A", "Test^A", true),
            ("Test", "Test^A", false),
            ("Test*", "Test^A", true),
            ("T?st^A", "Test^A", true),
            ("test^a^^", "Test^A", true),
            ("muller*", "Müller^A", true),
            ("Mu\u{308}ller^A", "MÜLLER^A", true),
            ("*山田*", "Yamada^Taro=山田^太郎", true),
            ("yamada^taro", "Yamada^Taro=山田^太郎", true),
            ("A", "", false),
        ] {
            check(VR::PN, wanted, value, fits);
        }
        check(VR::LO, "*-1*", "AB-12", true);
        check(VR::CS, "CT\\MR", "MR", true);
        check(VR::CS, "CT", "MR", false);
        check(VR::UI, "1.2\\1.3", "1.3", true);
        check(VR::UI, "1.*", "1.3", false);
        check(VR::IS, "007", "7", true);
        check(VR::IS, "7", "70", false);
    }

    #[test]
    fn days_and_times() {
        for (wanted, value, fits) in [
            ("20240115", "20240115", true),
            ("20240115", "20240116", false),
            ("20240115-", "20240116", true),
            ("-20240115", "20240116", false),
            ("20240110-20240115", "20240115", true),
            ("2024.01.15", "20240115", true),
            ("-20240115", "", false),
        ] {
            check(VR::DA, wanted, value, fits);
        }
        for (wanted, value, fits) in [
            ("10", "105959", true),
            ("-10", "105959", true),
            ("-10", "110000", false),
            ("1015-", "101459", false),
            ("101500.000000-101600.5", "101600", true),
        ] {
            check(VR::TM, wanted, value, fits);
        }
        for wrong in [
            "2024",
            "2024011a",
            "-",
            "20240115-x",
            "20240115-20240116-20240117",
        ] {
            assert!(!is_sound(VR::DA, wrong), "{wrong}");
        }
        assert!(is_sound(VR::DA, "*") && is_sound(VR::DA, ""));
    }
}
