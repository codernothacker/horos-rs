//! Colour tables by name, for [`crate::Clut::Named`].

use std::sync::OnceLock;

/// 256 opaque colours. The windowed grey value picks one.
pub type ColorTable = [[u8; 4]; 256];

/// One table a line: its name, a tab, and 256 colours as RRGGBB. See NOTICE for the origin.
const TABLES: &str = include_str!("color_tables.txt");

fn tables() -> &'static [(&'static str, ColorTable)] {
    static PARSED: OnceLock<Vec<(&'static str, ColorTable)>> = OnceLock::new();
    PARSED.get_or_init(|| TABLES.lines().filter_map(parse).collect())
}

fn parse(line: &'static str) -> Option<(&'static str, ColorTable)> {
    let (name, colors) = line.split_once('\t')?;
    let mut table = [[0, 0, 0, 255]; 256];
    for (i, color) in table.iter_mut().enumerate() {
        for (c, value) in color[..3].iter_mut().enumerate() {
            let at = (i * 3 + c) * 2;
            *value = u8::from_str_radix(colors.get(at..at + 2)?, 16).ok()?;
        }
    }
    Some((name, table))
}

/// In alphabetical order.
pub fn color_table_names() -> impl Iterator<Item = &'static str> {
    tables().iter().map(|t| t.0)
}

pub fn color_table(name: &str) -> Option<&'static ColorTable> {
    tables().iter().find(|t| t.0 == name).map(|t| &t.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_a_table() {
        assert_eq!(color_table_names().count(), TABLES.lines().count());
        let mut names: Vec<_> = color_table_names().collect();
        names.dedup();
        assert_eq!(names.len(), 25);
        assert_eq!(color_table("Gray"), None);
        for name in names {
            let table = color_table(name).unwrap();
            assert!(table.iter().all(|c| c[3] == 255), "{name}");
            assert!(table.iter().any(|c| *c != table[0]), "{name}");
        }
        // As published for matplotlib: viridis goes from (68, 1, 84) to (253, 231, 37).
        let viridis = color_table("Viridis").unwrap();
        assert_eq!(viridis[0], [68, 1, 84, 255]);
        assert_eq!(viridis[255], [253, 231, 37, 255]);
    }
}
