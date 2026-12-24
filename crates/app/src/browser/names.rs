//! Names of patients as people say them, from the parts that DICOM gives.

use viewer_library::display_name;

/// A name in one or two lines, and how it is written in other letters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Name {
    /// The part that is said first, then the other one. One of them may be empty.
    pub parts: [String; 2],
    /// The other ways to write it that the images have.
    pub also: Vec<String>,
}

/// `Family^Given^Middle^Prefix^Suffix`, in up to three ways to write it, divided by `=`.
pub fn name(value: &str) -> Name {
    let mut ways = value.split('=').filter_map(way);
    let parts = ways.next().unwrap_or_default();
    let mut also: Vec<String> = Vec::new();
    for other in ways {
        let other = joined(&other);
        if other != joined(&parts) && !also.contains(&other) {
            also.push(other);
        }
    }
    Name { parts, also }
}

fn joined(parts: &[String; 2]) -> String {
    let filled = parts.iter().filter(|p| !p.is_empty());
    filled.map(String::as_str).collect::<Vec<_>>().join(" ")
}

fn way(value: &str) -> Option<[String; 2]> {
    if display_name(value).is_empty() {
        return None;
    }
    let mut parts = value.split('^').map(|p| {
        let words: Vec<&str> = p.split_whitespace().collect();
        words.join(" ")
    });
    let mut next = || parts.next().unwrap_or_default();
    let [family, given, middle, prefix, suffix] = std::array::from_fn(|_| next());
    let row = |parts: [&str; 3]| {
        let parts = parts.into_iter().filter(|p| !p.is_empty());
        parts.collect::<Vec<_>>().join(" ")
    };
    let given = row([&prefix, &given, &middle]);
    let family = row([&family, &suffix, ""]);
    // In China, Japan, Korea and Vietnam the family name is said first. Its letters tell.
    let parts = if family.chars().any(is_eastern) {
        [family, given]
    } else {
        [given, family]
    };
    Some(match parts {
        [first, second] if first.is_empty() => [second, first],
        parts => parts,
    })
}

fn is_eastern(letter: char) -> bool {
    matches!(u32::from(letter),
        0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F
        | 0x20000..=0x3FFFF)
}

impl Name {
    pub fn line(&self) -> String {
        match joined(&self.parts) {
            name if name.is_empty() => "No name".into(),
            name => name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_say_what_is_said_first() {
        for (value, first, second) in [
            ("Example^Maria", "Maria", "Example"),
            ("Example^Maria^Anna^Dr.^MD", "Dr. Maria Anna", "Example MD"),
            ("van der  Example^Jan", "Jan", "van der Example"),
            ("Example Maria", "Example Maria", ""),
            ("^Maria", "Maria", ""),
            ("Example^", "Example", ""),
            ("", "", ""),
            ("^^", "", ""),
            (
                "\u{5c71}\u{7530}^\u{592a}\u{90ce}",
                "\u{5c71}\u{7530}",
                "\u{592a}\u{90ce}",
            ),
            ("\u{ae40}^\u{d76c}\u{c911}", "\u{ae40}", "\u{d76c}\u{c911}"),
        ] {
            assert_eq!(name(value).parts, [first, second], "{value}");
        }
        assert_eq!(name("").line(), "No name");
        assert_eq!(name("Example^Maria").line(), "Maria Example");
    }

    #[test]
    fn other_letters_are_kept_beside_it() {
        let n = name("Yamada^Tarou=\u{5c71}\u{7530}^\u{592a}\u{90ce}=\u{3084}^\u{305f}");
        assert_eq!(n.line(), "Tarou Yamada");
        assert_eq!(
            n.also,
            ["\u{5c71}\u{7530} \u{592a}\u{90ce}", "\u{3084} \u{305f}"]
        );
        let n = name("=\u{5c71}\u{7530}^\u{592a}\u{90ce}");
        assert_eq!(n.line(), "\u{5c71}\u{7530} \u{592a}\u{90ce}");
        assert!(n.also.is_empty());
        assert!(name("A^B=A^B").also.is_empty());
    }
}
