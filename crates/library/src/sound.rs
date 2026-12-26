//! Names that sound alike, for people who heard a name and do not know how it is written.
//!
//! This is Soundex as the National Archives of the USA describe it, with one addition that Horos
//! has in a similar way: a few beginnings that sound the same are written in one way first.
//! Words that are not in Latin letters have no code and are only found as they are.

use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;

use crate::error::Result;

/// Of a folded word. None when it is no word of Latin letters, or a single one.
pub(crate) fn code(word: &str) -> Option<String> {
    if word.len() < 2 || !word.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let same = [("kn", "n"), ("pf", "f"), ("ph", "f"), ("k", "c")];
    let found = same.iter().find(|(from, _)| word.starts_with(from));
    let word = match found {
        Some((from, to)) => format!("{to}{}", &word[from.len()..]),
        None => word.to_owned(),
    };
    let digit = |b: u8| match b {
        b'b' | b'f' | b'p' | b'v' => b'1',
        b'c' | b'g' | b'j' | b'k' | b'q' | b's' | b'x' | b'z' => b'2',
        b'd' | b't' => b'3',
        b'l' => b'4',
        b'm' | b'n' => b'5',
        b'r' => b'6',
        _ => 0,
    };
    let letters = word.as_bytes();
    let mut code = vec![letters[0]];
    let mut last = digit(letters[0]);
    for letter in &letters[1..] {
        let now = digit(*letter);
        if now != 0 && now != last {
            code.push(now);
            if code.len() == 4 {
                break;
            }
        }
        // Between two letters with the same number, h and w do not count, but vowels do.
        if !matches!(letter, b'h' | b'w') {
            last = now;
        }
    }
    code.resize(4, b'0');
    String::from_utf8(code).ok()
}

fn has(folded: &str, wanted: &str) -> bool {
    let mut words = folded.split([' ', '-', '\'']);
    words.any(|w| code(w).is_some_and(|c| c == wanted))
}

/// Whether the two folded names have the same first word, by sound, or the first two the other
/// way round.
pub(crate) fn alike(a: &str, b: &str) -> bool {
    let codes = |name: &str| -> Vec<String> {
        let words = name.split([' ', '-', '\'']).filter(|w| !w.is_empty());
        words
            .take(2)
            .map(|w| code(w).unwrap_or_else(|| w.to_owned()))
            .collect()
    };
    let (a, b) = (codes(a), codes(b));
    let (Some(first), Some(other)) = (a.first(), b.first()) else {
        return false;
    };
    first == other || (a.len() == 2 && b.len() == 2 && a[0] == b[1] && a[1] == b[0])
}

/// Makes `sounds_like(folded name, code)` and more known to the connection.
pub(crate) fn register(db: &Connection) -> Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("sounds_like", 2, flags, |values| {
        let name = values.get_raw(0).as_str()?;
        Ok(has(name, values.get_raw(1).as_str()?))
    })?;
    // `holds(text, folded word)`, for texts that are not stored folded.
    db.create_scalar_function("holds", 2, flags, |values| {
        let text = values.get_raw(0).as_str_or_null()?.unwrap_or_default();
        Ok(crate::text::holds(text, values.get_raw(1).as_str()?))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first ones are from the description of the National Archives and from Knuth.
    #[test]
    fn codes() {
        for (word, wanted) in [
            ("washington", "w252"),
            ("lee", "l000"),
            ("gutierrez", "g362"),
            ("jackson", "j250"),
            ("tymczak", "t522"),
            ("vandeusen", "v532"),
            ("ashcraft", "a261"),
            ("robert", "r163"),
            ("rupert", "r163"),
            ("rubin", "r150"),
            ("honeyman", "h555"),
            ("euler", "e460"),
            ("hilbert", "h416"),
            ("lloyd", "l300"),
            // The one that differs: P236 there.
            ("pfister", "f236"),
            ("christina", "c623"),
            ("kristina", "c623"),
        ] {
            assert_eq!(code(word).as_deref(), Some(wanted), "{word}");
        }
        for word in ["", "m", "山田", "ex1", "o'neil"] {
            assert_eq!(code(word), None, "{word}");
        }
    }

    #[test]
    fn spellings_of_one_name_are_alike() {
        for (a, b) in [
            ("meyer", "maier"),
            ("schmidt", "schmitt"),
            ("mueller", "muller"),
            ("knudsen", "nudsen"),
            ("philipp", "filip"),
        ] {
            assert_eq!(code(a), code(b), "{a} {b}");
        }
        assert_ne!(code("meyer"), code("maler"));
        assert!(alike("meyer anna", "maier hanna"));
        assert!(alike("anna meyer", "maier ana"));
        assert!(!alike("meyer anna", "berger anna"));
        assert!(alike("山田 太郎", "山田 花子") && !alike("", ""));
    }
}
