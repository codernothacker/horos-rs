//! "Save Database List As": the studies of the list as text for a spreadsheet.
//!
//! Horos writes the columns that are shown, with tabs between them. Here dates are written as
//! 2025-01-31, which every spreadsheet reads in the same way.

use super::Browser;
use super::dialog::{Asked, Dialog, choose};
use super::table::Column;
use super::words;
use super::work::Done;
use crate::theme;
use chrono::TimeZone;
use eframe::egui::Ui;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use viewer_library::{Library, Separator, StudyId, StudyQuery, StudyRow, table_row, write_whole};

const NAME: &str = "Horos Database List.csv";
/// Rows that are read at once, so that nobody waits long for the library.
const ROWS: u32 = 2000;

#[derive(Clone)]
pub struct ListDialog {
    /// Only these, if there are any and `only` is set.
    selected: Vec<StudyId>,
    pub only: bool,
    pub all_columns: bool,
    pub separator: Separator,
    focused: bool,
}

/// What is written.
#[derive(Clone)]
struct Order {
    query: StudyQuery,
    only: Option<HashSet<StudyId>>,
    columns: Vec<Column>,
    separator: Separator,
}

fn separator_name(separator: Separator) -> &'static str {
    match separator {
        Separator::Comma => "Comma",
        Separator::Semicolon => "Semicolon",
        Separator::Tab => "Tab",
    }
}

impl ListDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading("Save Database List As");
        let all = list.total.unwrap_or(0) as usize;
        if !self.selected.is_empty() {
            let some = words::studies(self.selected.len());
            ui.radio_value(&mut self.only, true, format!("Only the selected: {some}"));
            let all = format!("The whole list as it is now: {}", words::studies(all));
            ui.radio_value(&mut self.only, false, all);
            ui.add_space(6.0);
        }
        let shown = "The columns that are shown, except reports";
        ui.radio_value(&mut self.all_columns, false, shown);
        ui.radio_value(&mut self.all_columns, true, "All columns, except reports");
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Between the columns:");
            for one in Separator::ALL {
                ui.radio_value(&mut self.separator, one, separator_name(one));
            }
        });
        let hint = "Where 0.5 is written as 0,5, spreadsheets expect the semicolon.";
        ui.colored_label(theme::DIM, hint);
        ui.add_space(6.0);
        ui.colored_label(
            theme::WARN,
            "The file has names, IDs and dates of birth of the patients in it. Whoever gets it can \
             read them.",
        );
        ui.colored_label(
            theme::DIM,
            "An apostrophe is put before texts that a spreadsheet would take for a formula. \
             Import IDs with zeros at the beginning as text, or the spreadsheet drops the zeros.",
        );
        ui.add_space(8.0);
        let count = match self.only && !self.selected.is_empty() {
            true => self.selected.len(),
            false => all,
        };
        let yes = format!("Save {}…", words::studies(count));
        match choose(ui, &yes, count > 0, false, &mut self.focused) {
            Asked::Yes => {
                let order = self.order(list);
                list.save_list_as(order);
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }

    fn order(&self, list: &Browser) -> Order {
        let shown = |c: &Column| list.columns.iter().any(|s| s.column == *c);
        let mut columns: Vec<Column> = match self.all_columns {
            true => Column::ALL.to_vec(),
            false => list.columns.iter().map(|s| s.column).collect(),
        };
        if !shown(&Column::Name) && !self.all_columns {
            columns.insert(0, Column::Name);
        }
        columns.retain(|c| *c != Column::Report);
        let only = self.only && !self.selected.is_empty();
        Order {
            query: list.query.clone(),
            only: only.then(|| self.selected.iter().copied().collect()),
            columns,
            separator: self.separator,
        }
    }
}

fn day(value: &str) -> String {
    match value.as_bytes() {
        all if all.len() == 8 && all.iter().all(u8::is_ascii_digit) => {
            format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..])
        }
        _ => value.to_owned(),
    }
}

fn moment(seconds: i64) -> String {
    let local = chrono::Local.timestamp_opt(seconds, 0).single();
    local.map_or_else(String::new, |t| t.format("%Y-%m-%d %H:%M:%S").to_string())
}

fn cell(column: Column, row: &StudyRow) -> String {
    match column {
        Column::StudyDate => {
            let time = &row.study_time;
            let clock = match time.get(..6) {
                Some(t) if t.bytes().all(|b| b.is_ascii_digit()) => {
                    format!(" {}:{}:{}", &t[..2], &t[2..4], &t[4..])
                }
                _ => String::new(),
            };
            format!("{}{clock}", day(&row.study_date))
        }
        Column::BirthDate => day(&row.patient_birth_date),
        Column::Added => moment(row.date_added),
        Column::Opened => row.date_opened.map_or_else(String::new, moment),
        Column::Arrived => moment(row.date_arrived),
        Column::Lock if row.locked => "Locked".into(),
        column => (column.info().text)(row),
    }
}

/// Gives how many studies are in the file. It is there only when it is complete.
fn write(library: &Library, order: &Order, path: &Path) -> Result<usize, String> {
    // Spreadsheets take a file without this mark for one in an old character set.
    let mut text = String::from("\u{feff}");
    let titles: Vec<_> = order.columns.iter().map(|c| c.info().title).collect();
    table_row(&titles, order.separator, &mut text);
    let mut query = StudyQuery {
        offset: 0,
        limit: Some(ROWS),
        ..order.query.clone()
    };
    // Something may arrive between two parts, and moves the others.
    let mut seen = HashSet::new();
    loop {
        let rows = library.studies(&query).map_err(|e| e.to_string())?.rows;
        for row in &rows {
            let wanted = order
                .only
                .as_ref()
                .is_none_or(|only| only.contains(&row.id));
            if wanted && seen.insert(row.id) {
                let cells: Vec<_> = order.columns.iter().map(|c| cell(*c, row)).collect();
                table_row(&cells, order.separator, &mut text);
            }
        }
        if rows.len() < ROWS as usize {
            break;
        }
        query.offset += ROWS;
    }
    write_whole(path, text.as_bytes()).map_err(|e| e.kind().to_string())?;
    Ok(seen.len())
}

impl Browser {
    /// Asks what is wanted, before the name of the file.
    pub fn ask_save_list(&mut self) {
        let selected = self.selected();
        self.dialog = Some(Dialog::List(ListDialog {
            only: selected.len() > 1,
            selected,
            all_columns: false,
            separator: Separator::default(),
            focused: false,
        }));
    }

    pub fn list_dialog(&mut self) -> Option<&mut ListDialog> {
        match &mut self.dialog {
            Some(Dialog::List(d)) => Some(d),
            _ => None,
        }
    }

    fn save_list_as(&mut self, order: Order) {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter("Text for spreadsheets", &["csv", "txt"])
            .set_file_name(NAME)
            .save_file();
        self.long(move |library| {
            let path = pollster::block_on(dialog).map(|f| f.path().to_owned());
            Done::ListSaved(path.map(|path| write(library, &order, &path)))
        });
    }

    /// What is chosen in the dialog, without the one for the name. For the tests and `--flow`.
    pub fn save_list(&mut self, path: PathBuf) {
        let Some(order) = self.list_dialog().map(|d| d.clone()).map(|d| d.order(self)) else {
            return;
        };
        self.close_dialog();
        self.long(move |library| Done::ListSaved(Some(write(library, &order, &path))));
    }

    pub(super) fn list_saved(&mut self, done: Option<Result<usize, String>>) {
        match done {
            None => {}
            Some(Ok(n)) => self.say(
                format!(
                    "Saved a list of {}. The file has the names of the patients in it.",
                    words::studies(n)
                ),
                false,
            ),
            Some(Err(e)) => self.say(format!("The list was not saved: {e}"), true),
        }
    }
}
