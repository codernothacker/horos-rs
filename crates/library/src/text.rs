//! Normal forms of text and dates for searching and comparing.

use unicode_normalization::UnicodeNormalization;

/// Drop case, accents, vowel points and character width. Marks of scripts
/// where they are letters of their own (Indic, Thai, kana) are kept.
pub(crate) fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let marks = |c: &char| {
        !matches!(*c,
            '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0487}' | '\u{0591}'..='\u{05BD}'
            | '\u{05BF}'..='\u{05C7}' | '\u{0610}'..='\u{061A}' | '\u{0640}'
            | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}'
            | '\u{200B}'..='\u{200F}')
    };
    for c in s.nfkd().filter(marks).flat_map(char::to_lowercase) {
        match c {
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'ø' => out.push('o'),
            'đ' | 'ð' => out.push('d'),
            'ł' => out.push('l'),
            'ħ' => out.push('h'),
            'ı' => out.push('i'),
            'þ' => out.push_str("th"),
            'ς' => out.push('σ'),
            // Left over from lowercasing a dotted capital I.
            '\u{0307}' => {}
            c => out.push(c),
        }
    }
    out.nfc().collect()
}

/// Folded words, one space apart. Name separators count as spaces.
pub(crate) fn fold_words(s: &str) -> String {
    let folded = fold(s);
    let words = folded.split(|c: char| c.is_whitespace() || matches!(c, '^' | '=' | ',' | '\0'));
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    words.join(" ")
}

/// Whether the text has this folded word. Of plain letters without making another text, as a
/// search looks at several of them in every study.
pub(crate) fn holds(text: &str, word: &str) -> bool {
    if !text.is_ascii() {
        return fold(text).contains(word);
    }
    let (text, word) = (text.as_bytes(), word.as_bytes());
    word.is_empty()
        || text
            .windows(word.len())
            .any(|w| w.eq_ignore_ascii_case(word))
}

/// Who a study belongs to: name, patient ID and birth date, compared without
/// case, accents and width, as in Horos. Only the first group of the name
/// counts, so a later file with an added ideographic name still matches.
pub(crate) fn patient_key(name: &str, id: &str, birth_date: &str) -> String {
    let name = name.replace('-', " ");
    let name = crate::display_name(&name);
    let id: String = fold(id).split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}\u{1f}{id}\u{1f}{birth_date}", fold_words(&name))
}

/// `YYYYMMDD`, also from the old `YYYY.MM.DD`; empty when it is not a date.
pub(crate) fn date(s: &str) -> String {
    let digits: String = s
        .chars()
        .filter(|c| !matches!(c, '.' | '-' | ' '))
        .collect();
    let valid = digits.len() >= 8
        && digits.as_bytes()[..8].iter().all(u8::is_ascii_digit)
        && matches!(digits[4..6].parse(), Ok(1..=12))
        && matches!(digits[6..8].parse(), Ok(1..=31));
    if valid {
        digits[..8].to_owned()
    } else {
        String::new()
    }
}

/// `HHMMSS`, also from `HH:MM:SS` or shortened times; empty when invalid.
pub(crate) fn time(s: &str) -> String {
    let whole = s.split('.').next().unwrap_or_default();
    let mut digits: String = whole.chars().filter(|c| !matches!(c, ':' | ' ')).collect();
    if !matches!(digits.len(), 2 | 4 | 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return String::new();
    }
    while digits.len() < 6 {
        digits.push('0');
    }
    let ok = digits[..2] < *"24" && digits[2..4] < *"60" && digits[4..] < *"61";
    if ok { digits } else { String::new() }
}

/// The name with everything replaced that Windows does not take in the name of a file.
pub fn file_name(name: &str) -> String {
    const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    let bad = |c: char| {
        c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
    };
    let name: String = name
        .nfc()
        .map(|c| {
            if bad(c) || ('\u{F000}'..='\u{F0FF}').contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let name = name.trim_matches(' ').trim_end_matches(['.', ' ']);
    let (stem, end) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 10 => name.split_at(dot),
        _ => (name, ""),
    };
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let is_port = ["COM", "LPT"].iter().any(|p| {
        device
            .strip_prefix(p)
            .is_some_and(|n| n.chars().count() == 1)
    });
    let mark = if RESERVED.contains(&device.as_str()) || is_port || stem.is_empty() {
        "_"
    } else {
        ""
    };
    let stem: String = stem.chars().take(100).collect();
    format!("{mark}{}{end}", stem.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding() {
        for (a, b) in [
            ("MÜLLER^Jürgen", "muller jurgen"),
            ("Ｙａｍａｄａ＾Ｔａｒｏ", "yamada taro"),
            ("Łukasz Ørsted Straße", "lukasz orsted strasse"),
            ("İSTANBUL Isparta", "istanbul isparta"),
            ("ΣΊΣΥΦΟΣ", "σισυφοσ"),
            ("Ёлкин", "елкин"),
            ("山田^太郎", "山田 太郎"),
            ("김희중", "김희중"),
            ("مُحَمَّد", "محمد"),
        ] {
            assert_eq!(fold_words(a), b);
        }
        // Different kana and Indic vowels stay different.
        assert_ne!(fold("が"), fold("か"));
        assert_ne!(fold("कि"), fold("क"));
    }

    #[test]
    fn dates_and_times() {
        assert_eq!(date("1993.10.20"), "19931020");
        assert_eq!(date("20241301"), "");
        assert_eq!(date("é0241201"), "");
        assert_eq!(time("0930"), "093000");
        assert_eq!(time("235960.123"), "235960");
        assert_eq!(time("250000"), "");
    }

    #[test]
    fn patient_identity() {
        let a = patient_key("Doe-Smith^Zoë=絵", "id 1", "19700101");
        assert_eq!(a, patient_key("DOE SMITH^ZOE", "ID 1", "19700101"));
        assert_ne!(a, patient_key("DOE SMITH^ZOE", "ID 2", "19700101"));
    }
}
