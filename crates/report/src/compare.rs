//! Whether a PDF is about the patient of the study. It helps to notice a wrong file, and
//! proves nothing.

use dicom_dictionary_std::tags;
use unicode_normalization::UnicodeNormalization;
use viewer_dicom_core::DicomFile;

use crate::pdf_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Yes,
    /// The text has something else, or nothing.
    No,
    /// The study has no such value.
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compared {
    Text {
        name: Found,
        id: Found,
    },
    /// The PDF is encrypted, damaged or has only pictures.
    NoText,
}

impl Compared {
    /// Name and ID are both in the text. Otherwise the user must be asked.
    pub fn agrees(self) -> bool {
        let yes = Found::Yes;
        self == Self::Text { name: yes, id: yes }
    }
}

/// Words in small letters, with one space between them.
fn words(text: &str) -> Vec<String> {
    let text: String = text.nfkc().flat_map(char::to_lowercase).collect();
    // Again, since small letters can come apart.
    let text: String = text.nfkc().collect();
    let words = text.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|w| !w.is_empty());
    words.map(str::to_owned).collect()
}

/// Family and given name must be there: one after the other, or each as words of its own.
/// Titles and middle names may be missing.
fn has_name(text: &[String], name: &str) -> bool {
    let joined = text.concat();
    name.split('=').any(|group| {
        let parts = group.split('^').map(words).filter(|w| !w.is_empty());
        let parts: Vec<_> = parts.take(2).collect();
        if parts.is_empty() {
            return false;
        }
        let inside = |part: &Vec<String>| text.windows(part.len()).any(|w| w == &part[..]);
        // Without small and capital letters there are often no spaces either.
        let whole: Vec<_> = parts.iter().map(|p| p.concat()).collect();
        let one = whole.concat();
        let no_words = !one.chars().any(char::is_lowercase) && one.chars().count() > 2;
        parts.iter().all(inside) || no_words && joined.contains(&one)
    })
}

/// The ID with nothing before or after it that would make it another one. One or two
/// characters are found in every text, so they never count.
fn has_id(text: &str, id: &str) -> bool {
    let plain = |text: &str| -> String {
        let text: String = text.nfkc().flat_map(char::to_lowercase).collect();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let (text, id) = (plain(text), plain(id));
    if id.chars().count() < 3 {
        return false;
    }
    // A letter or number, also after one sign such as in 12-34.
    fn goes_on(mut rest: impl Iterator<Item = char>) -> bool {
        match rest.next() {
            Some(c) if c.is_alphanumeric() => true,
            Some('-' | '_' | '.' | '/' | '\\') => rest.next().is_some_and(char::is_alphanumeric),
            _ => false,
        }
    }
    text.match_indices(&id).any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + id.len()..]);
        !goes_on(before.chars().rev()) && !goes_on(after.chars())
    })
}

/// Compares the text of a PDF with an image of the study.
pub fn compare(pdf: &[u8], image: &DicomFile) -> Compared {
    let Some(text) = pdf_text::text(pdf) else {
        return Compared::NoText;
    };
    let known = words(&text);
    let data = image.data_set();
    let get = |tag| {
        let value = data.get(tag).and_then(|e| e.to_str().ok());
        value.map(|v| v.trim().to_owned()).unwrap_or_default()
    };
    let found = |value: &str, is: bool| match words(value).is_empty() {
        true => Found::Nothing,
        false if is => Found::Yes,
        false => Found::No,
    };
    let (name, id) = (get(tags::PATIENT_NAME), get(tags::PATIENT_ID));
    Compared::Text {
        name: found(&name, has_name(&known, &name)),
        id: found(&id, has_id(&text, &id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_ids() {
        let text = words("Report. Example-Smith, ANN Mu\u{308}ller; ID: ex 12-34, 山田太郎");
        for name in [
            "Example-Smith^Ann",
            "Example Smith^Ann^Maria^Dr",
            "Müller^Ann",
            "Other^Name=山田^太郎",
            "Smith",
            "SMITH^ann",
        ] {
            assert!(has_name(&text, name), "{name}");
        }
        for name in [
            "Example^Anne",
            "Example^An",
            "Muller^Ann",
            "Smit",
            "",
            "^",
            "=山川^太郎",
        ] {
            assert!(!has_name(&text, name), "{name}");
        }
        let text = "ID: EX 12-34, other 5/6-7.\nno. 890\n AB1234";
        for id in ["12-34", "ex 12-34", "5/6-7", "890", "ab1234 "] {
            assert!(has_id(text, id), "{id}");
        }
        for id in [
            "12-3", "2-34", "34", "/6-7", "6-7", "1234", "AB123", "1", "", "-", "89",
        ] {
            assert!(!has_id(text, id), "{id}");
        }
    }
}
