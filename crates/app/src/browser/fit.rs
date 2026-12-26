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

/// The width that each column needs for what is in the list.
#[derive(Default)]
pub struct Fit {
    /// In the order of [`Column::ALL`]. Empty until there are studies.
    needs: Vec<f32>,
    /// What the whole title takes, with the mark of the order, in the same order.
    titles: Vec<f32>,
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
        let mut spare = room;
        let fits = |c: &Column| {
            spare -= self.tight(*c);
            spare >= 0.0 || *c == Column::Name
        };
        let mut chosen: Vec<Column> = Column::RANKS.into_iter().take_while(fits).collect();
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
        if resized || self.needs.is_empty() || rows.len() >= 2 * self.rows {
            self.needs = new;
            self.rows = rows.len();
        } else {
            for (old, new) in self.needs.iter_mut().zip(new) {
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
        Column::Report if rows.iter().any(|r| r.modalities.iter().any(|m| m == "DOC")) => {
            info.width
        }
        // With the marks before the name.
        Column::Name => (widest + INDENT + PADDING + 14.0 + 3.0).min(340.0),
        Column::Id => (widest + edges).min(180.0),
        Column::Description => (widest + edges).min(360.0),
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
