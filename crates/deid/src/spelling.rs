//! Names in the spellings that people use for them.
//!
//! Case, accents, vowel points and width do not count. Letters that are also written as two
//! (ä, ö, ü, å and ø) are the same as those, and as the letter without its accent. Name
//! parts are the same with a hyphen, apostrophe or space between them, and as one word.
//!
//! How much of a text has to be the name depends on its length, as short names are in
//! ordinary words by chance:
//!
//! - five letters or more: anywhere, also inside of a word;
//! - two to four letters: only as a whole word, or with an s at the end;
//! - one letter: never, as it is an initial;
//! - Chinese characters: one, anywhere, as there are no spaces. Other scripts without
//!   capitals: two, and in Hebrew and Arabic three; below that as a whole word.
//!
//! Titles, modalities, and particles beside a longer name are no names.

use std::collections::BTreeSet;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

const TITLES: &[&str] = &[
    "dr", "med", "prof", "phd", "md", "mr", "mrs", "ms", "jr", "sr", "ii", "iii", "iv", "herr",
    "frau", "ct", "us", "pt", "nm", "cr", "dx", "xa", "rf",
];

const PARTICLES: &[&str] = &[
    "de", "da", "di", "du", "do", "del", "der", "den", "des", "dos", "das", "la", "le", "las",
    "los", "el", "al", "il", "van", "von", "vom", "zu", "zum", "zur", "af", "av", "bin", "ibn",
    "bint", "abu", "ben", "ter", "ten", "te", "und", "and", "y", "e",
];

/// A letter without accents: as one letter, or as people write it who have only the letters
/// from A to Z.
#[derive(Clone, Copy, PartialEq)]
enum Umlauts {
    Plain,
    Two,
}

fn fold(text: &str, umlauts: Umlauts) -> String {
    let mut out = String::with_capacity(text.len());
    let small = text.nfkc().flat_map(char::to_lowercase);
    for c in small.nfc() {
        let two = match c {
            'ä' => "ae",
            'ö' | 'ø' | 'ǿ' => "oe",
            'ü' => "ue",
            'å' => "aa",
            _ => "",
        };
        if umlauts == Umlauts::Two && !two.is_empty() {
            out.push_str(two);
            continue;
        }
        for c in std::iter::once(c).nfd().filter(|c| !is_accent(*c)) {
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
                c => out.push(c),
            }
        }
    }
    out.nfc().collect()
}

/// Accents and vowel points, but not the marks of scripts where they are letters.
fn is_accent(c: char) -> bool {
    matches!(c,
        '\u{0300}'..='\u{036F}' | '\u{0483}'..='\u{0487}' | '\u{0591}'..='\u{05BD}'
        | '\u{05BF}'..='\u{05C7}' | '\u{0610}'..='\u{061A}' | '\u{0640}'
        | '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{1AB0}'..='\u{1AFF}'
        | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}'
        | '\u{200B}'..='\u{200F}' | '\u{00AD}')
}

/// Some apostrophes are letters for Unicode.
fn is_letter(c: char) -> bool {
    (c.is_alphabetic() || is_combining_mark(c)) && !matches!(c, '\u{02B0}'..='\u{02FF}')
}

/// The words, in which a small letter before a capital is an end too if `capitals`.
fn words(text: &str, umlauts: Umlauts, capitals: bool) -> Vec<String> {
    let mut divided = String::with_capacity(text.len());
    let mut small = false;
    for c in text.nfc() {
        if capitals && small && c.is_uppercase() {
            divided.push(' ');
        }
        small = c.is_lowercase();
        divided.push(c);
    }
    let folded = fold(&divided, umlauts);
    let words = folded.split(|c| !is_letter(c)).filter(|w| !w.is_empty());
    words.map(str::to_owned).collect()
}

/// From how many letters on a name counts inside of a word.
fn inside_from(name: &str) -> usize {
    match name.chars().next() {
        Some(
            '\u{2E80}'..='\u{2FDF}'
            | '\u{3400}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}',
        ) => 1,
        Some('\u{0590}'..='\u{08FF}') => 3,
        Some(c) if c.to_uppercase().ne([c]) => 5,
        _ => 2,
    }
}

/// One name, folded and without what stands between its parts.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Name {
    text: String,
    letters: usize,
    /// How many words it is.
    parts: usize,
    inside: bool,
}

impl Name {
    /// `plain` is the same name with one letter for each, as `Böhm` is no longer than `Bohm`.
    fn new(parts: &[String], plain: &[String]) -> Option<Self> {
        let text = parts.concat();
        let letters = plain.iter().map(|p| shorter(p).chars().count()).sum();
        let inside = letters >= inside_from(&text);
        // An initial.
        let initial = letters < 2 && text.is_ascii();
        (letters > 0 && !initial).then_some(Self {
            text,
            letters,
            parts: parts.len(),
            inside,
        })
    }

    /// Whether it counts inside of a word.
    pub fn is_inside(&self) -> bool {
        self.inside
    }

    /// Whether these words begin with the name.
    fn begins(&self, words: &[String]) -> bool {
        let mut rest = self.text.as_str();
        for (count, word) in words.iter().enumerate() {
            if let Some(left) = rest.strip_prefix(word.as_str()) {
                rest = left;
                if !rest.is_empty() {
                    continue;
                }
                // Otherwise two short words are a name by chance.
                return self.letters >= 5 || matches!(count + 1, n if n == 1 || n == self.parts);
            }
            let end = word.strip_prefix(rest);
            let joined = count == 0 || self.letters >= 5 || count + 1 == self.parts;
            return joined && end.is_some_and(|end| self.inside || end == "s");
        }
        false
    }
}

/// Text in all forms in which names are looked for in it.
pub(crate) struct Text(Vec<Vec<String>>);

impl Text {
    pub fn new(text: &str) -> Self {
        let mut forms = Vec::new();
        for umlauts in [Umlauts::Plain, Umlauts::Two] {
            for capitals in [false, true] {
                let words = words(text, umlauts, capitals);
                // `Mueller` can stand for `Muller`.
                let short = words.iter().map(|w| shorter(w));
                let short = short.zip(&words).map(|(s, w)| match s.chars().count() {
                    ..4 => w.clone(),
                    _ => s,
                });
                let short: Vec<String> = short.collect();
                for words in [short, words] {
                    if !forms.contains(&words) {
                        forms.push(words);
                    }
                }
            }
        }
        Self(forms)
    }

    /// Whether it has one of the names of so many letters.
    pub fn names<'n>(&self, names: impl IntoIterator<Item = &'n Name>, shortest: usize) -> bool {
        names.into_iter().any(|name| {
            (name.inside || name.text.chars().count() >= shortest)
                && self.0.iter().any(|words| {
                    name.inside && words.iter().any(|w| w.contains(&name.text))
                        || (0..words.len()).any(|at| name.begins(&words[at..]))
                })
        })
    }
}

/// Adds a name in the form that DICOM gives it (family^given=…), or one that counts only as
/// a whole.
pub(crate) fn add(names: &mut BTreeSet<Name>, name: &str, whole: bool) {
    for group in name.split(['=', '\\']) {
        let read = |umlauts| -> Vec<Vec<String>> {
            let components = group.split('^');
            components.map(|c| words(c, umlauts, false)).collect()
        };
        let plain = read(Umlauts::Plain);
        for components in [&read(Umlauts::Two), &plain] {
            let mut add = |parts: &[String], plain: &[String]| {
                names.extend(Name::new(parts, plain));
                // As `Mueller` can be `Müller`, it can also be `Muller`. Not where little is
                // left of the name.
                let short: Vec<_> = parts.iter().map(|p| shorter(p)).collect();
                names.extend(Name::new(&short, plain).filter(|n| n.letters >= 4));
            };
            if whole {
                add(&components.concat(), &plain.concat());
                continue;
            }
            for (component, plain) in components.iter().zip(&plain) {
                let is_particle = |w: &String| PARTICLES.contains(&w.as_str());
                let longer = |w: &String| !is_particle(w) && w.chars().count() >= 3;
                let longer = component.iter().any(longer);
                for (word, plain) in component.iter().zip(plain) {
                    if !TITLES.contains(&word.as_str()) && !(longer && is_particle(word)) {
                        add(std::slice::from_ref(word), std::slice::from_ref(plain));
                    }
                }
                let title = |w: &String| TITLES.contains(&w.as_str());
                if component.len() > 1 && !component.iter().all(title) {
                    add(component, plain);
                }
            }
            if let ([family, given, ..], [plain, plain_given, ..]) =
                (components.as_slice(), plain.as_slice())
                && !family.is_empty()
                && !given.is_empty()
            {
                let [family, given] = [family.as_slice(), given];
                let [plain, plain_given] = [plain.as_slice(), plain_given];
                add(&[family, given].concat(), &[plain, plain_given].concat());
                add(&[given, family].concat(), &[plain_given, plain].concat());
            }
        }
    }
}

/// With one letter for `ae`, `oe`, `ue` and `aa`, but not in names like `Bauer` and `Neuer`.
fn shorter(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut before = [' '; 2];
    for c in word.chars() {
        let umlaut = c == 'e'
            && match before {
                [_, 'a' | 'o'] => true,
                [first, 'u'] => !matches!(first, 'a' | 'e' | 'o' | 'q'),
                _ => false,
            };
        // `Håkansson` is `Haakansson` for some.
        if !umlaut && !(c == 'a' && before[1] == 'a') {
            out.push(c);
        }
        before = [before[1], c];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, text: &str) -> bool {
        let mut names = BTreeSet::new();
        add(&mut names, name, false);
        Text::new(text).names(&names, 0)
    }

    #[test]
    fn other_spellings_are_the_same_name() {
        for group in [
            &["Müller", "Muller", "Mueller", "MÜLLER", "Mu\u{308}ller"][..],
            &["Groß", "Gross", "GROSS", "GROẞ"],
            &["Lefévre", "Lefevre", "LEFE\u{301}VRE"],
            &["Sørensen", "Sorensen", "Soerensen", "Sörensen"],
            &["Håkansson", "Hakansson", "Haakansson"],
            &["Muñoz", "Munoz", "Mun\u{303}oz"],
            &["Łukasz", "Lukasz"],
            &["Kjær", "Kjaer", "Kjär"],
            &["Bär", "Baer", "BÄR"],
            &[
                "O'Brien",
                "O’Brien",
                "OBrien",
                "O Brien",
                "Oʼbrien",
                "o-brien",
            ],
            &[
                "Müller-Lüdenscheid",
                "Mueller Luedenscheid",
                "MullerLudenscheid",
            ],
            &["Al-Hassan", "Al Hassan", "Alhassan"],
            &["D'Or", "D Or", "D’OR"],
            &["Ｍüｌｌｅｒ", "Muller"],
            &["Παπαδόπουλος", "ΠΑΠΑΔΟΠΟΥΛΟΣ"],
            &["Семёнов", "Семенов"],
        ] {
            for name in group {
                for text in group {
                    assert!(found(name, text), "{name} in {text}");
                    let text = format!("ROI 1, {text}: 5mm");
                    assert!(found(name, &text), "{name} in {text}");
                }
            }
        }
    }

    #[test]
    fn names_in_a_text() {
        for (name, text) in [
            ("Müller^Eva", "Frau Muellers Befund"),
            ("Müller^Eva", "HerrMuller_links"),
            ("Müller^Eva", "EVA_1"),
            ("Müller^Eva", "Eva's knee"),
            ("Müller^Eva", "Eva2"),
            ("Müller-Lüdenscheid^Eva", "Luedenscheid"),
            ("Klug^Hans", "KLUGHANS"),
            ("Klug^Hans", "hansklug"),
            ("Klug^Hans", "ThoraxKlug"),
            ("Li^Bo", "Herr LI, links"),
            ("Li^Bo", "libo"),
            ("Le^Van", "Le"),
            ("van de Berg^Jan", "Vandeberg"),
            ("王^小明", "前王先生"),
            ("X=山田^太郎=ヤマダ^タロウ", "ﾔﾏﾀﾞさん"),
            ("김^민준", "민준님"),
            ("김^민준", "김 님"),
            ("كريم", "وكريم"),
        ] {
            assert!(found(name, text), "{name} in {text}");
        }
    }

    #[test]
    fn ordinary_words_are_no_names() {
        for (name, text) in [
            ("Lea^Ute", "Clean, acute, minute"),
            ("Ida^Ann", "scanner, manned, Friday"),
            ("Tim^Ron", "time, coronal, anterior"),
            ("Bär^Eva", "Barium, evaluation"),
            ("Baer", "bar"),
            ("Haas", "has"),
            ("Li^Bo", "links, Bogen, l i, liver"),
            ("Mark^Rose", "marker, Rosette"),
            ("Kern^Lang", "Kerne, Langzeit"),
            ("Stein^Hans", "ist ein Han solo"),
            ("Dor", "d or"),
            ("Böhm^A", "Böhmen A a"),
            ("van de Berg^Jan", "van de der"),
            ("Klug^Hans^^Dr. med.", "Dr. med. N. N."),
            ("HEAD^MR", "MR of the forehead"),
            ("Neuer^Sam", "Neurology, same"),
            ("김^민준", "김치"),
            ("Müller", "Miller, Mull, Moller"),
            ("", "x"),
            ("^^=", ""),
        ] {
            assert!(!found(name, text), "{name} in {text}");
        }
    }

    #[test]
    fn whole_names() {
        let mut names = BTreeSet::new();
        add(&mut names, "Klinikum Süd-Ost", true);
        let found = |text| Text::new(text).names(&names, 0);
        assert!(found("KLINIKUM SUED OST") && found("am Klinikum Südosts"));
        assert!(!found("Klinikum") && !found("Süd") && !found("Klinikum Süd"));
    }
}
