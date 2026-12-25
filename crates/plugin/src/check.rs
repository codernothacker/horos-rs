//! Text from a plug-in, before anybody sees it.

/// Without control characters and without those that turn the direction of the text around it,
/// with single spaces, and not longer than so many characters.
pub fn clean(text: &str, longest: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()) {
        let mut word = word.chars().filter(|c| !is_hidden(*c)).peekable();
        if word.peek().is_none() {
            continue;
        }
        if count > 0 && count < longest {
            out.push(' ');
            count += 1;
        }
        for c in word {
            if count >= longest {
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// The same with its line breaks.
pub fn clean_lines(text: &str, longest: usize) -> String {
    let mut out = String::new();
    let mut left = longest;
    for line in text.lines() {
        let line = clean(line, left);
        left = left.saturating_sub(line.chars().count() + 1);
        out.push_str(&line);
        out.push('\n');
        if left == 0 {
            break;
        }
    }
    out.trim().to_owned()
}

/// Marks without width, and those for the direction of writing.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
        | '\u{feff}' | '\u{fff0}'..='\u{ffff}' | '\u{e0000}'..='\u{e0fff}' | '\u{ad}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_plain_and_not_too_long() {
        assert_eq!(clean("  Mean \t of\r\n lung\0 ", 40), "Mean of lung");
        assert_eq!(clean("abc\u{202e}fed", 40), "abcfed");
        assert_eq!(clean("\u{200b} \u{200b}", 40), "");
        assert_eq!(clean("äöüß 12", 4), "äöüß");
        assert_eq!(clean("ab cd", 3), "ab ");
        assert_eq!(clean(&"x".repeat(1 << 20), 10).len(), 10);
        assert_eq!(clean_lines("one\n\x1btwo  2\n\n", 40), "one\ntwo 2");
        assert_eq!(clean_lines(&"a\n".repeat(1000), 6), "a\na\na");
    }
}
