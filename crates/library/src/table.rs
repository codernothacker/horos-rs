//! Rows of text for spreadsheets (RFC 4180), in which no cell can become a formula.

/// Between the cells of a row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Separator {
    #[default]
    Comma,
    /// For a spreadsheet in a language that writes 0,5.
    Semicolon,
    Tab,
}

impl Separator {
    pub const ALL: [Self; 3] = [Self::Comma, Self::Semicolon, Self::Tab];

    pub fn letter(self) -> char {
        match self {
            Self::Comma => ',',
            Self::Semicolon => ';',
            Self::Tab => '\t',
        }
    }
}

/// What a formula can begin with, also in letters of full width.
fn begins_formula(c: char) -> bool {
    "=+-@\u{ff1d}\u{ff0b}\u{ff0d}\u{ff20}".contains(c)
}

/// Adds a row with its end. Each cell stays on one line and within quotes, and an apostrophe is
/// put before what a spreadsheet could take for a formula. That is also so after a letter that
/// separates cells: a program that expects another one than ours would begin a new cell there.
pub fn table_row<S: AsRef<str>>(cells: &[S], separator: Separator, out: &mut String) {
    for (n, cell) in cells.iter().enumerate() {
        if n > 0 {
            out.push(separator.letter());
        }
        out.push('"');
        let mut begins = true;
        for c in cell.as_ref().trim().chars() {
            let c = if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            };
            if begins && begins_formula(c) {
                out.push('\'');
            }
            // Spaces and quotes before a formula do not always keep it from being one.
            begins = matches!(c, ',' | ';' | '|' | '"') || (begins && c.is_whitespace());
            if c == '"' {
                out.push('"');
            }
            out.push(c);
        }
        out.push('"');
    }
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str], separator: Separator) -> String {
        let mut out = String::new();
        table_row(cells, separator, &mut out);
        out
    }

    #[test]
    fn cells_are_quoted() {
        let comma = Separator::Comma;
        assert_eq!(row(&["a", "", "b c"], comma), "\"a\",\"\",\"b c\"\r\n");
        assert_eq!(
            row(&["say \"no\"", "1, 2"], comma),
            "\"say \"\"no\"\"\",\"1, 2\"\r\n"
        );
        assert_eq!(
            row(&["a\r\nb", "c\td"], Separator::Tab),
            "\"a  b\"\t\"c d\"\r\n"
        );
        assert_eq!(
            row(&["0012", "é"], Separator::Semicolon),
            "\"0012\";\"é\"\r\n"
        );
    }

    #[test]
    fn no_cell_is_a_formula() {
        for (cell, safe) in [
            ("=1+1", "'=1+1"),
            ("+49 30", "'+49 30"),
            ("-5", "'-5"),
            ("@SUM(A1)", "'@SUM(A1)"),
            ("\t=1", "'=1"),
            ("\u{ff1d}1", "'\u{ff1d}1"),
            ("a;=1", "a;'=1"),
            ("a, -1", "a, '-1"),
            ("\"=1", "\"\"'=1"),
            // Not at a beginning.
            ("T1-T2 = 3", "T1-T2 = 3"),
            ("a+b@c", "a+b@c"),
        ] {
            assert_eq!(row(&[cell], Separator::Comma), format!("\"{safe}\"\r\n"));
        }
        // What another separator makes of it: no part begins with one, whatever it is.
        let line = row(&["x,;|\t=2+5+cmd", "y;\"=1\""], Separator::Comma);
        for separator in [',', ';', '\t', '|'] {
            for part in line.split(separator) {
                let part = part.trim_start_matches(['"', ' ']);
                assert!(!part.starts_with(['=', '+', '-', '@']), "{line}");
            }
        }
    }
}
