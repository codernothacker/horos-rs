//! Colour tables, opacity tables and windows of Horos: from one file with a colour table, as
//! Horos saves it, or from a copy of its settings, which has all of them. The files are not
//! trusted. What is not as it should be is left out and counted.

use crate::plist::{self, Value};
use std::collections::BTreeMap;

/// Larger files are not read. The settings of Horos have some hundred kilobytes.
pub const LARGEST_TABLES: u64 = 16 << 20;
/// Of each kind.
const MOST: usize = 200;

/// What was found, in the order of the names. The names are as in the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tables {
    pub colors: Vec<(String, [[u8; 3]; 256])>,
    /// Points with a step from 0 to 255 and an opacity from 0 to 1, by their steps.
    pub opacities: Vec<(String, Vec<[f32; 2]>)>,
    /// Level and width.
    pub windows: Vec<(String, [f64; 2])>,
    /// Entries that cannot be used.
    pub refused: usize,
}

impl Tables {
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.opacities.is_empty() && self.windows.is_empty()
    }
}

/// `name` is for a file with one table, which does not name it. `None` when it is no property
/// list.
pub fn read_tables(bytes: &[u8], name: &str) -> Option<Tables> {
    if bytes.len() as u64 > LARGEST_TABLES {
        return None;
    }
    let file = plist::read(bytes)?;
    let mut found = Tables::default();
    if file.get("Red").is_some() {
        match colors(&file) {
            Some(table) => found.colors.push((name.to_owned(), table)),
            None => found.refused += 1,
        }
        return Some(found);
    }
    if file.get("Points").is_some() {
        match opacity(&file) {
            Some(points) => found.opacities.push((name.to_owned(), points)),
            None => found.refused += 1,
        }
        return Some(found);
    }
    (found.colors, found.refused) = each(&file, "CLUT", colors);
    let (opacities, refused) = each(&file, "OPACITY", opacity);
    found.opacities = opacities;
    found.refused += refused;
    // The name of the key has changed with the versions.
    for key in ["WLWW3", "WLWW2", "WLWW"] {
        let (windows, refused) = each(&file, key, window);
        if !windows.is_empty() || refused > 0 {
            found.windows = windows;
            found.refused += refused;
            break;
        }
    }
    Some(found)
}

fn each<T>(file: &Value, key: &str, read: fn(&Value) -> Option<T>) -> (Vec<(String, T)>, usize) {
    let Some(Value::Dict(all)) = file.get(key) else {
        return (Vec::new(), 0);
    };
    let mut found = Vec::new();
    let mut refused = all.len().saturating_sub(MOST);
    for (name, value) in all.iter().take(MOST) {
        match read(value) {
            Some(value) => found.push((name.clone(), value)),
            None => refused += 1,
        }
    }
    (found, refused)
}

fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(n) => *n,
        Value::Text(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    number.is_finite().then_some(number)
}

fn colors(table: &Value) -> Option<[[u8; 3]; 256]> {
    let channel = |key| {
        let Some(Value::List(values)) = table.get(key) else {
            return None;
        };
        let values = values.iter().map(|v| {
            let value = number(v)?.round();
            (0.0..=255.0).contains(&value).then_some(value as u8)
        });
        values
            .collect::<Option<Vec<u8>>>()
            .filter(|v| v.len() == 256)
    };
    let [red, green, blue] = [channel("Red")?, channel("Green")?, channel("Blue")?];
    Some(std::array::from_fn(|i| [red[i], green[i], blue[i]]))
}

/// The points are texts such as `{1180, 0.05}`: the step and 1000 more, and the opacity.
fn opacity(table: &Value) -> Option<Vec<[f32; 2]>> {
    let Some(Value::List(all)) = table.get("Points") else {
        return None;
    };
    if all.is_empty() || all.len() > 300 {
        return None;
    }
    let point = |value: &Value| {
        let text = value.text()?.trim();
        let (x, y) = text.strip_prefix('{')?.strip_suffix('}')?.split_once(',')?;
        let [x, y] = [x, y].map(|v| v.trim().parse::<f32>().ok());
        let (step, y) = (x? - 1000.0, y?);
        // The table of Horos ends at 256, one after the last step.
        let inside = (0.0..=256.0).contains(&step) && (0.0..=1.0).contains(&y);
        inside.then(|| [step.min(255.0), y])
    };
    let mut points = all.iter().map(point).collect::<Option<Vec<_>>>()?;
    points.sort_by(|a, b| a[0].total_cmp(&b[0]));
    points.dedup_by_key(|p| p[0]);
    Some(points)
}

fn window(value: &Value) -> Option<[f64; 2]> {
    let Value::List(both) = value else {
        return None;
    };
    let [level, width] = both.as_slice() else {
        return None;
    };
    let [level, width] = [number(level)?, number(width)?];
    let usable = level.abs() <= 1e9 && width > 0.0 && width <= 1e9;
    usable.then_some([level, width])
}

/// A file with this table that Horos can read.
pub fn write_color_table(colors: &[[u8; 3]; 256]) -> String {
    let channel = |c: usize| {
        let values = colors.iter().map(|v| Value::Number(v[c].into()));
        Value::List(values.collect())
    };
    let all = [("Red", 0), ("Green", 1), ("Blue", 2)];
    let all = all.map(|(name, c)| (name.to_owned(), channel(c)));
    plist::write(&Value::Dict(BTreeMap::from(all)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrapped(inner: &str) -> String {
        format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{inner}</dict></plist>")
    }

    fn list(values: impl Iterator<Item = i32>) -> String {
        let all: String = values.map(|v| format!("<integer>{v}</integer>")).collect();
        format!("<array>{all}</array>")
    }

    fn table(red: impl Iterator<Item = i32>) -> String {
        format!(
            "<key>Red</key>{}<key>Green</key>{}<key>Blue</key>{}",
            list(red),
            list((0..256).map(|i| 255 - i)),
            list((0..256).map(|_| 7)),
        )
    }

    #[test]
    fn a_colour_table_of_horos() {
        let file = wrapped(&table(0..256));
        let found = read_tables(file.as_bytes(), "Mine").unwrap();
        assert_eq!((found.colors.len(), found.refused), (1, 0));
        let (name, colors) = &found.colors[0];
        assert_eq!(name, "Mine");
        assert_eq!((colors[0], colors[200]), ([0, 255, 7], [200, 55, 7]));
        // And back.
        let again = write_color_table(colors);
        assert_eq!(read_tables(again.as_bytes(), "Mine").unwrap(), found);
    }

    #[test]
    fn a_table_that_is_not_whole_is_refused() {
        for red in [
            wrapped(&table(0..255)),
            wrapped(&table(1..257)),
            wrapped(&table(-1..255)),
            wrapped("<key>Red</key><string>x</string>"),
            wrapped("<key>Points</key><array><string>{900, 1}</string></array>"),
            wrapped("<key>Points</key><array><string>{1000, nan}</string></array>"),
            wrapped("<key>Points</key><array/>"),
        ] {
            let found = read_tables(red.as_bytes(), "x").unwrap();
            assert!(found.is_empty());
            assert_eq!(found.refused, 1);
        }
        assert_eq!(read_tables(b"no list", "x"), None);
        assert_eq!(read_tables(b"", "x"), None);
    }

    #[test]
    fn the_settings_of_horos_have_all_of_them() {
        let inner = format!(
            "<key>CLUT</key><dict><key>A</key><dict>{}</dict><key>B</key><dict/></dict>\
             <key>OPACITY</key><dict><key>Smooth Table</key><dict><key>Points</key><array>\
             <string>{{1200, 0.5}}</string><string>{{1180, 0.05}}</string>\
             <string>{{1256, 1}}</string></array></dict></dict>\
             <key>WLWW3</key><dict><key>Liver</key><array><real>60</real><real>150.5</real>\
             </array><key>None</key><array><real>60</real><real>0</real></array></dict>\
             <key>other</key><string>text</string>",
            table(0..256)
        );
        let found = read_tables(wrapped(&inner).as_bytes(), "x").unwrap();
        assert_eq!(found.colors[0].0, "A");
        let points = vec![[180.0, 0.05], [200.0, 0.5], [255.0, 1.0]];
        assert_eq!(found.opacities, [("Smooth Table".to_owned(), points)]);
        assert_eq!(found.windows, [("Liver".to_owned(), [60.0, 150.5])]);
        assert_eq!(found.refused, 2);
    }
}
