//! How wide the columns of the list are until the user says so, and how high its lines.

use super::settings::Shown;
use super::split::PADDING;
use super::table::{Column, INDENT};
use super::{Browser, dates};
use crate::look::{self, Weight};
use eframe::egui::{FontId, Ui};
use serde::{Deserialize, Serialize};
use viewer_library::StudyRow;

/// Height of the lines of the lists. Horos calls it the size of the text of the database.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowSize {
    Small,
    #[default]
    Regular,
    Large,
}

impl RowSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Regular, Self::Large];
    pub const NAMES: [&str; 3] = ["Small", "Regular", "Large"];

    pub fn height(self) -> f32 {
        match self {
            Self::Small => 17.0,
            Self::Regular => super::split::ROW,
            Self::Large => 26.0,
        }
    }

    pub fn text(self) -> f32 {
        match self {
            Self::Small => 12.0,
            Self::Regular => look::SMALL,
            Self::Large => look::LARGE,
        }
    }
}

/// Of so many studies nearly all fit into a column.
const NEARLY_ALL: f32 = 0.9;
/// Nobody has the whole window for one word.
const MOST: f32 = 200.0;
/// A description, before other columns get their room.
const DESCRIPTION: f32 = 360.0;
/// A column with something for fewer studies than this comes after the others.
const SELDOM: f32 = 0.25;
/// These are always there first, and get what they need before there is a column more.
const FIRST: [Column; 6] = [
    Column::Name,
    Column::StudyDate,
    Column::Modality,
    Column::Description,
    Column::Images,
    Column::Id,
];

/// The width that each column needs for what is in the list.
#[derive(Default)]
pub struct Fit {
    /// In the order of [`Column::ALL`]. Empty until there are studies.
    needs: Vec<f32>,
    /// What the whole title takes, with the mark of the order, in the same order.
    titles: Vec<f32>,
    /// The share of the studies that have something there, in the same order.
    filled: Vec<f32>,
    /// Studies that were looked at.
    rows: usize,
    of: Option<(u64, RowSize)>,
}

impl Fit {
    pub fn width(&self, column: Column) -> f32 {
        let at = Column::ALL.iter().position(|c| *c == column);
        let need = at.and_then(|i| self.needs.get(i)).copied();
        need.unwrap_or_else(|| column.info().width)
    }

    /// The least width with which it is still worth to be shown without being asked for.
    pub(super) fn tight(&self, column: Column) -> f32 {
        let need = self.width(column);
        match column {
            Column::Name => need.clamp(120.0, 172.0),
            Column::Description => need.min(105.0),
            Column::Id => need.min(100.0),
            _ => need,
        }
    }

    /// What is shown until the user chooses something else: as many columns as there is room
    /// for. What is left goes to the names, the IDs and the descriptions, then to titles that
    /// would be cut.
    pub(super) fn columns(&self, room: f32) -> Vec<Shown> {
        let mut chosen = self.chosen(room);
        chosen.sort_by_key(|c| Column::ALL.iter().position(|a| a == c));
        let shown = |column| Shown {
            column,
            width: self.tight(column),
        };
        let mut shown: Vec<Shown> = chosen.into_iter().map(shown).collect();
        let mut spare = (room - shown.iter().map(|s| s.width).sum::<f32>()).max(0.0);
        for column in [Column::Name, Column::Id, Column::Description] {
            if let Some(s) = shown.iter_mut().find(|s| s.column == column) {
                let more = (self.width(column) - s.width).clamp(0.0, spare);
                s.width += more;
                spare -= more;
            }
        }
        for column in Column::RANKS {
            let title = Column::ALL.iter().position(|c| *c == column);
            let title = title.and_then(|i| self.titles.get(i)).copied();
            if let Some(s) = shown.iter_mut().find(|s| s.column == column) {
                let more = (title.unwrap_or(0.0) - s.width).max(0.0);
                if more <= spare {
                    s.width += more;
                    spare -= more;
                }
            }
        }
        shown
    }

    /// The columns that fit, in the order of their worth.
    fn chosen(&self, room: f32) -> Vec<Column> {
        let mut spare = room;
        let known = !self.filled.is_empty();
        if !known {
            let fits = |c: &Column| {
                spare -= self.tight(*c);
                spare >= 0.0 || *c == Column::Name
            };
            return Column::RANKS.into_iter().take_while(fits).collect();
        }
        let filled = |c: Column| {
            let at = Column::ALL.iter().position(|a| *a == c);
            at.and_then(|i| self.filled.get(i)).copied().unwrap_or(0.0)
        };
        // One can also do something in these two.
        let is_used = |c: Column| matches!(c, Column::Report | Column::Lock);
        let mut chosen = Vec::new();
        for column in FIRST {
            if spare >= self.tight(column) || column == Column::Name {
                spare -= self.tight(column);
                chosen.push(column);
            }
        }
        for column in &chosen {
            let need = match column {
                Column::Name | Column::Id => self.width(*column),
                Column::Description => self.width(*column).min(DESCRIPTION),
                _ => continue,
            };
            spare -= (need - self.tight(*column)).max(0.0);
        }
        let others = Column::RANKS.into_iter().filter(|c| !FIRST.contains(c));
        let (often, seldom): (Vec<_>, Vec<_>) =
            others.partition(|c| filled(*c) >= SELDOM || is_used(*c));
        for column in often {
            spare -= self.tight(column);
            if spare < 0.0 {
                return chosen;
            }
            chosen.push(column);
        }
        // Whole descriptions go before columns with nothing in them.
        if chosen.contains(&Column::Description) {
            spare -= (self.width(Column::Description) - DESCRIPTION).max(0.0);
        }
        for column in seldom {
            spare -= self.tight(column);
            if spare < 0.0 {
                break;
            }
            chosen.push(column);
        }
        chosen
    }

    /// Looks at the studies of a new list. Its columns only become wider, so that they do not
    /// jump while somebody types, unless there are many more studies than before.
    fn look_at(&mut self, ui: &Ui, rows: &[StudyRow], of: (u64, RowSize)) {
        let size = of.1.text();
        let resized = self.of.is_none_or(|o| o.1 != of.1);
        self.of = Some(of);
        if self.titles.is_empty() {
            let title = |c: &Column| super::table::title_width(ui, c.info().title);
            self.titles = Column::ALL.iter().map(title).collect();
        }
        if rows.is_empty() {
            return;
        }
        let new = Column::ALL.iter().map(|c| need(ui, *c, rows, size));
        let new: Vec<f32> = new.collect();
        let filled = Column::ALL.iter().map(|c| filled(*c, rows)).collect();
        if resized || self.needs.is_empty() || rows.len() >= 2 * self.rows {
            self.needs = new;
            self.filled = filled;
            self.rows = rows.len();
        } else {
            for (old, new) in self.needs.iter_mut().zip(new) {
                *old = old.max(new);
            }
            for (old, new) in self.filled.iter_mut().zip(filled) {
                *old = old.max(new);
            }
            self.rows = self.rows.max(rows.len());
        }
    }
}

/// As wide as this text will be, without drawing it.
pub(super) fn width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.fonts_mut(|f| text.chars().map(|c| f.glyph_width(font, c)).sum())
}

/// The width of the longest day: the names of months and of days of the week may be written.
fn longest(ui: &Ui, font: &FontId, write: fn(&str) -> String) -> f32 {
    let wide = |month: u32, day: u32| width(ui, &write(&format!("2028{month:02}{day:02}")), font);
    let month = (1..=12).max_by(|a, b| wide(*a, 28).total_cmp(&wide(*b, 28)));
    let days = (22..=28).map(|day| wide(month.unwrap_or(1), day));
    days.fold(0.0, f32::max)
}

/// The share of these studies that have something in a column.
fn filled(column: Column, rows: &[StudyRow]) -> f32 {
    let text = column.info().text;
    let has = |r: &&StudyRow| match column {
        Column::Lock => r.locked,
        Column::Report => has_document(r),
        _ => !matches!(text(r).trim(), "" | "0"),
    };
    rows.iter().filter(has).count() as f32 / rows.len().max(1) as f32
}

fn has_document(row: &StudyRow) -> bool {
    row.modalities.iter().any(|m| m == "DOC")
}

/// Text for a cell that is too narrow for it: its beginning, or its beginning and its end, so
/// that no other text of the list could be behind it.
pub(super) fn short<'a>(
    text: &str,
    room: f32,
    width: impl Fn(&str) -> f32,
    others: impl Iterator<Item = &'a str> + Clone,
) -> String {
    if width(text) <= room {
        return text.to_owned();
    }
    let all: Vec<char> = text.chars().collect();
    // Of so many letters, with so many of them from the end.
    let cut = |kept: usize, last: usize| -> [String; 2] {
        let start: String = all[..kept - last].iter().collect();
        let end: String = all[all.len() - last..].iter().collect();
        [start.trim_end().into(), end.trim_start().into()]
    };
    let mut found: Option<String> = None;
    for share in [0.0, 0.3, 0.5, 0.7, 1.0] {
        let parts = |kept: usize| cut(kept, (kept as f32 * share).round() as usize);
        let fits = |kept: &usize| {
            let [start, end] = parts(*kept);
            width(&format!("{start}…{end}")) <= room
        };
        let Some(kept) = (1..all.len()).rev().find(fits) else {
            break;
        };
        let [start, end] = parts(kept);
        let could_be = |other: &str| {
            other != text
                && other.len() >= start.len() + end.len()
                && other.starts_with(&start)
                && other.ends_with(&end)
        };
        let said = format!("{start}…{end}");
        if !others.clone().any(could_be) {
            return said;
        }
        found.get_or_insert(said);
    }
    found.unwrap_or_else(|| "…".into())
}

fn need(ui: &Ui, column: Column, rows: &[StudyRow], size: f32) -> f32 {
    let info = column.info();
    let weight = match column {
        Column::Name => Weight::Semi,
        _ => Weight::Medium,
    };
    let font = look::text(size, weight);
    let mut all: Vec<f32> = rows
        .iter()
        .map(|row| width(ui, &(info.text)(row), &font))
        .collect();
    all.sort_by(f32::total_cmp);
    let widest = all.last().copied().unwrap_or(0.0);
    // A few long ones are cut. Where hardly any study has something, the column is narrow.
    let nearly = (all.len() as f32 * NEARLY_ALL).ceil() as usize;
    let nearly = all.get(nearly.saturating_sub(1)).copied().unwrap_or(0.0);
    // The glyphs are placed on whole pixels.
    let edges = 2.0 * PADDING + 3.0;
    let dated = |write: fn(&str) -> String| widest.max(longest(ui, &font, write)) + edges;
    let need = match column {
        Column::Lock => info.width,
        // Finished ones are among the images. For the word at a draft the least is enough.
        Column::Report if rows.iter().any(has_document) => info.width,
        // With the marks before the name.
        Column::Name => (widest + INDENT + PADDING + 14.0 + 3.0).min(340.0),
        Column::Id => (widest + edges).min(180.0),
        Column::Description => (widest + edges).min(600.0),
        Column::StudyDate | Column::Added | Column::Opened | Column::Arrived => {
            dated(|day| dates::taken(day, "225858"))
        }
        Column::BirthDate => dated(dates::day),
        // Numbers are never cut either: a part of one is another one.
        _ if info.right => widest + edges,
        _ => (nearly + edges).min(MOST),
    };
    need.max(info.least).ceil()
}

impl Browser {
    /// Once for each list that has arrived.
    pub(super) fn fit_columns(&mut self, ui: &Ui) {
        let of = (self.shown, self.rows);
        if !self.settled() || self.fit.of == Some(of) {
            return;
        }
        // The title that somebody has just clicked stays where it is.
        let resized = self.fit.of.is_none_or(|o| o.1 != of.1);
        if self.again == super::Again::Order && !resized && !self.fit.needs.is_empty() {
            self.fit.of = Some(of);
            return;
        }
        let page = self.visible.0 / super::PAGE;
        if let Some(rows) = self.pages.get(&page) {
            self.fit.look_at(ui, rows, of);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: [&str; 7] = [
        "CT CHEST W/O CONTRAST",
        "CT CHEST W/ CONTRAST",
        "CT CHEST WITHOUT CONTRAST",
        "CT CHEST WITH CONTRAST",
        "CT CHEST WITH CONTRAST EARLY",
        "MR HEAD",
        "CT",
    ];

    #[test]
    fn descriptions_that_differ_at_their_ends_are_told_apart() {
        let width = |t: &str| t.chars().count() as f32;
        for room in 13..30 {
            let shown = PLAIN.map(|t| short(t, room as f32, width, PLAIN.into_iter()));
            for (i, a) in shown.iter().enumerate() {
                assert!(width(a) <= room as f32, "{a}");
                assert!(!shown[..i].contains(a), "{room}: {shown:?}");
                let marked = a == PLAIN[i] || a.contains('…');
                assert!(marked, "{a} for {}", PLAIN[i]);
            }
        }
        // As before when there is nothing like it.
        let one = short("MR HEAD WITH CONTRAST", 10.0, width, PLAIN.into_iter());
        assert_eq!(one, "MR HEAD W…");
        assert_eq!(short("MR HEAD", 7.0, width, PLAIN.into_iter()), "MR HEAD");
        assert_eq!(short("MR HEAD", 0.0, width, PLAIN.into_iter()), "…");
    }

    fn fit_of(needs: &[(Column, f32, f32)]) -> Fit {
        let of = |c: &Column| needs.iter().find(|n| n.0 == *c);
        Fit {
            needs: Column::ALL
                .iter()
                .map(|c| of(c).map_or(70.0, |n| n.1))
                .collect(),
            filled: Column::ALL
                .iter()
                .map(|c| of(c).map_or(0.0, |n| n.2))
                .collect(),
            rows: 7,
            ..Default::default()
        }
    }

    #[test]
    fn empty_columns_leave_their_room_to_the_descriptions() {
        use Column as C;
        // As in a list at 1600 points with long descriptions.
        let fit = fit_of(&[
            (C::Name, 260.0, 1.0),
            (C::Id, 130.0, 1.0),
            (C::Description, 330.0, 1.0),
            (C::StudyDate, 140.0, 1.0),
            (C::Modality, 65.0, 1.0),
            (C::Images, 50.0, 1.0),
            (C::Accession, 119.0, 0.14),
            (C::Added, 140.0, 1.0),
            (C::Report, 30.0, 0.0),
            (C::Lock, 30.0, 0.0),
        ]);
        let shown = fit.columns(1190.0);
        let width = |c: C| shown.iter().find(|s| s.column == c).map(|s| s.width);
        for (column, whole) in [(C::Name, 260.0), (C::Id, 130.0), (C::Description, 330.0)] {
            assert!(
                width(column) >= Some(whole),
                "{column:?}: {:?}",
                width(column)
            );
        }
        assert!(width(C::Added).is_some());
        assert!(shown.iter().map(|s| s.width).sum::<f32>() <= 1190.0);
        // One with something for a few studies comes last, and is there when there is room.
        assert_eq!(width(C::Accession), None);
        assert_eq!(fit.columns(5000.0).len(), Column::RANKS.len());
        // Very long ones are whole before there are empty columns.
        let long = fit_of(&[(C::Description, 560.0, 1.0), (C::Name, 170.0, 1.0)]);
        let shown = long.columns(1300.0);
        let whole = |s: &&Shown| s.column == C::Description && s.width >= 560.0;
        assert!(shown.iter().any(|s| whole(&s)), "{:?}", shown.len());
        // In a narrow list the first ones are there.
        let narrow: Vec<C> = fit.columns(500.0).iter().map(|s| s.column).collect();
        assert!(
            narrow.contains(&C::Name) && narrow.contains(&C::Description),
            "{narrow:?}"
        );
    }
}
