//! Fields for a [`StudyFilter`]: beside the search text, and in the editor of smart albums.

use super::{date, icons, words};
use crate::theme;
use chrono::NaiveDate;
use eframe::egui::{self, Align, ComboBox, Layout, PopupCloseBehavior, Response, Ui, vec2};
use viewer_library::{DateRange, StudyFilter, StudyStatus};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Dates {
    #[default]
    Any,
    Between,
    Last,
    Since,
    Ago,
}

/// What the user has typed. Dates and numbers may be unfinished.
#[derive(Clone, Default, PartialEq)]
pub struct FilterForm {
    /// All but the dates and numbers of days and hours.
    pub plain: StudyFilter,
    dates: Dates,
    from: String,
    to: String,
    last: String,
    added: String,
    opened: String,
}

/// In which a study was made: hours back from now, or days back from today.
pub const INTERVALS: [(&str, &str); 13] = [
    ("1 h", "Last hour"),
    ("6 h", "Last 6 hours"),
    ("12 h", "Last 12 hours"),
    ("24 h", "Last 24 hours"),
    ("48 h", "Last 48 hours"),
    ("0", "Today"),
    ("1", "Since yesterday"),
    ("6", "Last 7 days"),
    ("13", "Last 14 days"),
    ("30", "One month"),
    ("91", "Three months"),
    ("182", "Six months"),
    ("365", "One year"),
];

/// A number that the user types, with "h" for hours.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Span {
    Days(u32),
    Hours(u32),
}

impl Span {
    fn text(days: Option<u32>, hours: Option<u32>) -> String {
        match (hours, days) {
            (Some(n), _) => format!("{n} h"),
            (None, Some(n)) => n.to_string(),
            (None, None) => String::new(),
        }
    }

    fn days(self) -> Option<u32> {
        match self {
            Self::Days(n) => Some(n),
            Self::Hours(_) => None,
        }
    }

    fn hours(self) -> Option<u32> {
        match self {
            Self::Hours(n) => Some(n),
            Self::Days(_) => None,
        }
    }
}

/// One condition, for clearing it alone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Text,
    Name,
    Id,
    Accession,
    Description,
    Comment,
    Modalities,
    Date,
    Added,
    Opened,
    Statuses,
    HasComment,
    KeyImages,
    Locked,
}

impl From<&StudyFilter> for FilterForm {
    fn from(filter: &StudyFilter) -> Self {
        let mut form = Self {
            plain: StudyFilter {
                study_date: None,
                added_within_days: None,
                opened_within_days: None,
                added_within_hours: None,
                opened_within_hours: None,
                ..filter.clone()
            },
            ..Self::default()
        };
        form.added = Span::text(filter.added_within_days, filter.added_within_hours);
        form.opened = Span::text(filter.opened_within_days, filter.opened_within_hours);
        match &filter.study_date {
            None => {}
            Some(DateRange::LastDays(n)) => {
                form.dates = Dates::Last;
                form.last = n.to_string();
            }
            Some(DateRange::SinceDays(n)) => {
                form.dates = Dates::Since;
                form.last = n.to_string();
            }
            Some(DateRange::DaysAgo(n)) => {
                form.dates = Dates::Ago;
                form.last = n.to_string();
            }
            Some(DateRange::LastHours(n)) => {
                form.dates = Dates::Last;
                form.last = Span::text(None, Some(*n));
            }
            Some(DateRange::Between { from, to }) => {
                form.dates = Dates::Between;
                form.from = iso(from.as_deref().unwrap_or_default());
                form.to = iso(to.as_deref().unwrap_or_default());
            }
        }
        form
    }
}

impl FilterForm {
    /// The filter, or what is wrong with the input.
    pub fn read(&self) -> Result<StudyFilter, String> {
        let study_date = match self.dates {
            Dates::Any => None,
            Dates::Last => span(&self.last, "Study date")?.map(|s| match s {
                Span::Days(n) => DateRange::LastDays(n),
                Span::Hours(n) => DateRange::LastHours(n),
            }),
            Dates::Ago => days(&self.last, "Study date")?.map(DateRange::DaysAgo),
            Dates::Since => days(&self.last, "Study date")?.map(DateRange::SinceDays),
            Dates::Between => {
                let (from, to) = (day(&self.from)?, day(&self.to)?);
                match (&from, &to) {
                    (None, None) => None,
                    (Some(from), Some(to)) if from > to => {
                        return Err("The first study date is after the last one".into());
                    }
                    _ => Some(DateRange::Between { from, to }),
                }
            }
        };
        let added = span(&self.added, "Added")?;
        let opened = span(&self.opened, "Opened")?;
        Ok(StudyFilter {
            study_date,
            added_within_days: added.and_then(Span::days),
            added_within_hours: added.and_then(Span::hours),
            opened_within_days: opened.and_then(Span::days),
            opened_within_hours: opened.and_then(Span::hours),
            ..self.plain.clone()
        })
    }

    /// The study date in words, when there is a condition for it.
    pub fn interval(&self) -> Option<String> {
        if self.dates == Dates::Any {
            return None;
        }
        let named = INTERVALS
            .iter()
            .find(|(last, _)| self.dates == Dates::Last && self.last.trim() == *last);
        Some(named.map_or("Custom", |n| n.1).to_owned())
    }

    /// The words that [`Self::set_last`] was called with.
    pub fn last_days(&self) -> Option<&str> {
        (self.dates == Dates::Last).then_some(self.last.trim())
    }

    /// One of [`INTERVALS`].
    pub fn set_last(&mut self, last: Option<&str>) {
        self.clear(Field::Date);
        if let Some(last) = last {
            self.dates = Dates::Last;
            self.last = last.to_owned();
        }
    }

    /// The fields "From" and "To" can be filled in.
    pub fn begin_custom_dates(&mut self) {
        self.dates = Dates::Between;
    }

    pub fn clear(&mut self, field: Field) {
        let f = &mut self.plain;
        match field {
            Field::Text => f.text.clear(),
            Field::Name => f.patient_name.clear(),
            Field::Id => f.patient_id.clear(),
            Field::Accession => f.accession_number.clear(),
            Field::Description => f.description.clear(),
            Field::Comment => f.comment.clear(),
            Field::Modalities => f.modalities.clear(),
            Field::Statuses => f.statuses.clear(),
            Field::HasComment => f.has_comment = None,
            Field::KeyImages => f.has_key_images = None,
            Field::Locked => f.locked = None,
            Field::Added => self.added.clear(),
            Field::Opened => self.opened.clear(),
            Field::Date => {
                self.dates = Dates::Any;
                self.from.clear();
                self.to.clear();
                self.last.clear();
            }
        }
    }

    /// All fields. Returns whether something was changed.
    pub fn ui(&mut self, ui: &mut Ui, modalities: &[String], with_text: bool) -> bool {
        let before = self.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            let f = &mut self.plain;
            if with_text {
                text(ui, "Any text", &mut f.text, 170.0);
            }
            text(ui, "Patient name", &mut f.patient_name, 130.0);
            text(ui, "Patient ID", &mut f.patient_id, 100.0);
            text(ui, "Accession number", &mut f.accession_number, 110.0);
            text(ui, "Description", &mut f.description, 130.0);
            text(ui, "Comment", &mut f.comment, 130.0);
            field(ui, "Modalities", 120.0, |ui| {
                modality_box(ui, "filter-modalities", &mut f.modalities, modalities)
            });
            field(ui, "Status", 120.0, |ui| status_box(ui, &mut f.statuses));
            self.dates_ui(ui);
            hinted(ui, "Added in the last days", &mut self.added, 126.0, HINT);
            hinted(ui, "Opened in the last days", &mut self.opened, 132.0, HINT);
            let f = &mut self.plain;
            flag(ui, "Has a comment", &mut f.has_comment);
            flag(ui, "Has key images", &mut f.has_key_images);
            flag(ui, "Locked", &mut f.locked);
        });
        if with_text {
            sounds_box(ui, &mut self.plain.sounds_alike);
        }
        if let Err(problem) = self.read() {
            ui.colored_label(theme::ERROR, problem);
        }
        *self != before
    }

    fn dates_ui(&mut self, ui: &mut Ui) {
        field(ui, "Study date", 120.0, |ui| {
            let name = |d| match d {
                Dates::Any => "Any date",
                Dates::Between => "From … to",
                Dates::Last => "In the last days",
                Dates::Since => "Last days or later",
                Dates::Ago => "Days ago, one day",
            };
            ComboBox::from_id_salt("dates")
                .selected_text(name(self.dates))
                .width(112.0)
                .show_ui(ui, |ui| {
                    for d in [
                        Dates::Any,
                        Dates::Between,
                        Dates::Last,
                        Dates::Since,
                        Dates::Ago,
                    ] {
                        ui.selectable_value(&mut self.dates, d, name(d));
                    }
                })
                .response
        });
        match self.dates {
            Dates::Any => {}
            Dates::Between => {
                hinted(ui, "From", &mut self.from, 88.0, "YYYY-MM-DD");
                hinted(ui, "To", &mut self.to, 88.0, "YYYY-MM-DD");
            }
            Dates::Last => hinted(ui, "Days or hours", &mut self.last, 84.0, HINT),
            Dates::Since => hinted(ui, "Days", &mut self.last, 60.0, "30"),
            Dates::Ago => hinted(ui, "Days ago", &mut self.last, 60.0, "1"),
        }
    }
}

pub fn sounds_box(ui: &mut Ui, on: &mut bool) -> Response {
    let hint = "Meier finds Mayer and Maier too. For names in Latin letters.";
    ui.checkbox(on, "Also patient names that sound alike")
        .on_hover_text(hint)
}

/// `YYYYMMDD` from this or from `YYYY-MM-DD`.
pub fn day(text: &str) -> Result<Option<String>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let digits: String = text.chars().filter(|c| *c != '-').collect();
    let whole = digits.len() == 8 && digits.bytes().all(|b| b.is_ascii_digit());
    match NaiveDate::parse_from_str(&digits, "%Y%m%d") {
        Ok(_) if whole => Ok(Some(digits)),
        _ => Err("A date is not complete. Write it as 2026-01-31".into()),
    }
}

const HINT: &str = "7 or 6 h";

fn span(text: &str, what: &str) -> Result<Option<Span>, String> {
    let text = text.trim();
    let hours = text.strip_suffix(['h', 'H']).map(str::trim_end);
    match hours {
        None => match days(text, what) {
            Ok(days) => Ok(days.map(Span::Days)),
            Err(e) => Err(format!("{e}, or of hours such as 6 h")),
        },
        Some(number) => match number.parse() {
            Ok(n) if n <= 24 * 36_500 => Ok(Some(Span::Hours(n))),
            _ => Err(format!("{what}: a number of hours is needed before the h")),
        },
    }
}

fn days(text: &str, what: &str) -> Result<Option<u32>, String> {
    match text.trim() {
        "" => Ok(None),
        text => match text.parse() {
            Ok(n) if n <= 36_500 => Ok(Some(n)),
            _ => Err(format!("{what}: a number of days is needed")),
        },
    }
}

/// Active conditions in words.
pub fn conditions(f: &StudyFilter) -> Vec<(Field, String)> {
    // Without `..`, so that a new field is not forgotten here: a list that is filtered
    // without saying so looks like the whole library.
    let StudyFilter {
        text,
        patient_name,
        patient_id,
        accession_number,
        description,
        comment,
        modalities,
        study_date,
        added_within_days,
        opened_within_days,
        added_within_hours,
        opened_within_hours,
        statuses,
        has_comment,
        has_key_images,
        locked,
        sounds_alike,
    } = f;
    let mut all = Vec::new();
    for (field, name, value) in [
        (Field::Text, "Text", text),
        (Field::Name, "Name", patient_name),
        (Field::Id, "ID", patient_id),
        (Field::Accession, "Accession", accession_number),
        (Field::Description, "Description", description),
        (Field::Comment, "Comment", comment),
    ] {
        if !value.trim().is_empty() {
            let sounds = *sounds_alike && matches!(field, Field::Text | Field::Name);
            let more = if sounds { " or a name like it" } else { "" };
            all.push((field, format!("{name}: {}{more}", value.trim())));
        }
    }
    if !modalities.is_empty() {
        all.push((Field::Modalities, modalities.join(" or ")));
    }
    match study_date {
        None => {}
        Some(DateRange::LastDays(n)) => all.push((Field::Date, within("Study", *n))),
        Some(DateRange::SinceDays(n)) => {
            let text = within("Study", *n) + " or later";
            all.push((Field::Date, text));
        }
        Some(DateRange::DaysAgo(n)) => {
            let text = match n {
                0 => "Study of today".into(),
                1 => "Study of yesterday".into(),
                n => format!("Study of {n} days ago"),
            };
            all.push((Field::Date, text));
        }
        Some(DateRange::LastHours(n)) => {
            all.push((Field::Date, within_hours("Study", *n)));
        }
        Some(DateRange::Between { from, to }) => {
            let text = match (from, to) {
                (Some(a), Some(b)) => format!("Study {} to {}", date(a), date(b)),
                (Some(a), None) => format!("Study from {}", date(a)),
                (None, Some(b)) => format!("Study until {}", date(b)),
                (None, None) => "Study with a date".into(),
            };
            all.push((Field::Date, text));
        }
    }
    for (field, name, days, hours) in [
        (Field::Added, "Added", added_within_days, added_within_hours),
        (
            Field::Opened,
            "Opened",
            opened_within_days,
            opened_within_hours,
        ),
    ] {
        let days = days.map(|n| within(name, n));
        let hours = hours.map(|n| within_hours(name, n));
        let texts: Vec<String> = days.into_iter().chain(hours).collect();
        if !texts.is_empty() {
            all.push((field, texts.join(" and ")));
        }
    }
    if !statuses.is_empty() {
        let names: Vec<_> = statuses.iter().map(|s| words::status(*s)).collect();
        all.push((Field::Statuses, names.join(" or ")));
    }
    for (field, value, yes, no) in [
        (
            Field::HasComment,
            has_comment,
            "With comment",
            "Without comment",
        ),
        (
            Field::KeyImages,
            has_key_images,
            "With key images",
            "Without key images",
        ),
        (Field::Locked, locked, "Locked", "Not locked"),
    ] {
        if let Some(value) = value {
            all.push((field, if *value { yes } else { no }.into()));
        }
    }
    all
}

fn within(what: &str, days: u32) -> String {
    format!(
        "{what} in the last {}",
        words::count(u64::from(days), "day", "days")
    )
}

fn within_hours(what: &str, hours: u32) -> String {
    format!(
        "{what} in the last {}",
        words::count(u64::from(hours), "hour", "hours")
    )
}

/// `YYYY-MM-DD`, as dates are typed.
fn iso(value: &str) -> String {
    match (value.get(..4), value.get(4..6), value.get(6..8)) {
        (Some(year), Some(month), Some(day)) if value.len() == 8 => {
            format!("{year}-{month}-{day}")
        }
        _ => value.to_owned(),
    }
}

/// A button with a cross that removes a condition. Returns whether it was used.
pub fn removable(ui: &mut Ui, text: &str) -> bool {
    let galley = theme::line(ui, text, theme::SMALL, theme::TEXT, 260.0);
    let size = vec2(galley.size().x + 30.0, 20.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let name = format!("Remove filter {text}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    let marked = response.hovered() || response.has_focus();
    let fill = if marked {
        theme::HOVER
    } else {
        theme::SELECTED
    };
    ui.painter().rect_filled(rect, theme::RADIUS, fill);
    let at = egui::pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, theme::TEXT);
    let cross = egui::pos2(rect.right() - 12.0, rect.center().y);
    theme::Symbol::draw(&icons::SmallClose, ui.painter(), cross, theme::TEXT);
    response.on_hover_text(name).clicked()
}

fn field(ui: &mut Ui, name: &str, width: f32, add: impl FnOnce(&mut Ui) -> Response) -> Response {
    let layout = Layout::top_down(Align::LEFT);
    ui.allocate_ui_with_layout(vec2(width, 44.0), layout, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 2.0;
        let label = ui.label(
            egui::RichText::new(name)
                .size(theme::SMALL)
                .color(theme::DIM),
        );
        add(ui).labelled_by(label.id)
    })
    .inner
}

fn text(ui: &mut Ui, name: &str, value: &mut String, width: f32) {
    hinted(ui, name, value, width, "");
}

fn hinted(ui: &mut Ui, name: &str, value: &mut String, width: f32, hint: &str) {
    field(ui, name, width, |ui| input(ui, value, width, hint));
}

pub fn input(ui: &mut Ui, value: &mut String, width: f32, hint: &str) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(width - 8.0)
            .align(egui::Align2::LEFT_CENTER)
            .min_size(vec2(0.0, theme::CONTROL)),
    )
}

fn flag(ui: &mut Ui, name: &str, value: &mut Option<bool>) {
    let text = |v| match v {
        None => "Any",
        Some(true) => "Yes",
        Some(false) => "No",
    };
    field(ui, name, 90.0, |ui| {
        ComboBox::from_id_salt(name)
            .selected_text(text(*value))
            .width(82.0)
            .show_ui(ui, |ui| {
                for v in [None, Some(true), Some(false)] {
                    ui.selectable_value(value, v, text(v));
                }
            })
            .response
    });
}

fn status_box(ui: &mut Ui, statuses: &mut Vec<StudyStatus>) -> Response {
    let text = match statuses.as_slice() {
        [] => "Any".to_owned(),
        [one] => words::status(*one).to_owned(),
        more => format!("{} of 5", more.len()),
    };
    ComboBox::from_id_salt("status")
        .selected_text(text)
        .width(112.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            for s in StudyStatus::ALL {
                choice(ui, statuses, s, words::status(s));
            }
        })
        .response
}

/// Nothing chosen means all.
pub fn modality_text(chosen: &[String]) -> String {
    match chosen {
        [] => "All modalities".to_owned(),
        [one] => one.clone(),
        [one, two] => format!("{one}, {two}"),
        more => format!("{} modalities", more.len()),
    }
}

pub fn modality_choices(ui: &mut Ui, chosen: &mut Vec<String>, known: &[String]) {
    if ui
        .selectable_label(chosen.is_empty(), "All modalities")
        .clicked()
    {
        chosen.clear();
    }
    // One that is no longer in the library can be taken out all the same.
    let gone: Vec<String> = chosen
        .iter()
        .filter(|m| !known.contains(m))
        .cloned()
        .collect();
    for m in known.iter().chain(&gone) {
        choice(ui, chosen, m.clone(), m);
    }
}

pub fn modality_box(ui: &mut Ui, id: &str, chosen: &mut Vec<String>, known: &[String]) -> Response {
    let list = ComboBox::from_id_salt(id)
        .selected_text(modality_text(chosen))
        .width(116.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| modality_choices(ui, chosen, known));
    list.response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Modality"));
    list.response
}

fn choice<T: PartialEq>(ui: &mut Ui, chosen: &mut Vec<T>, value: T, name: &str) {
    let mut on = chosen.contains(&value);
    if ui.checkbox(&mut on, name).changed() {
        if on {
            chosen.push(value);
        } else {
            chosen.retain(|v| *v != value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELDS: [Field; 14] = [
        Field::Text,
        Field::Name,
        Field::Id,
        Field::Accession,
        Field::Description,
        Field::Comment,
        Field::Modalities,
        Field::Date,
        Field::Added,
        Field::Opened,
        Field::Statuses,
        Field::HasComment,
        Field::KeyImages,
        Field::Locked,
    ];

    fn full() -> StudyFilter {
        StudyFilter {
            text: "a".into(),
            patient_name: "b".into(),
            patient_id: "c".into(),
            accession_number: "d".into(),
            description: "e".into(),
            comment: "f".into(),
            modalities: vec!["CT".into(), "PT".into()],
            study_date: Some(DateRange::Between {
                from: Some("20260131".into()),
                to: None,
            }),
            added_within_days: Some(7),
            added_within_hours: None,
            opened_within_days: None,
            opened_within_hours: Some(6),
            statuses: vec![StudyStatus::Unread, StudyStatus::Empty],
            has_comment: Some(true),
            has_key_images: Some(false),
            locked: Some(true),
            sounds_alike: false,
        }
    }

    #[test]
    fn names_that_sound_alike_are_said_where_they_count() {
        let filter = StudyFilter {
            sounds_alike: true,
            ..full()
        };
        let all = conditions(&filter);
        let words: Vec<_> = all.iter().map(|c| &c.1).collect();
        let said = words.iter().filter(|w| w.contains("or a name like it"));
        assert_eq!(said.count(), 2);
        assert!(words[2].ends_with(": c"), "{words:?}");
        // The form of an album does not lose it.
        assert_eq!(FilterForm::from(&filter).read(), Ok(filter));
    }

    #[test]
    fn every_condition_is_shown_and_can_be_cleared_alone() {
        let form = FilterForm::from(&full());
        assert!(form.read().is_ok_and(|f| f == full()));
        let shown = conditions(&full());
        assert_eq!(shown.iter().map(|c| c.0).collect::<Vec<_>>(), FIELDS);
        for field in FIELDS {
            let mut form = form.clone();
            form.clear(field);
            let left = conditions(&form.read().unwrap());
            assert_eq!(left.len(), FIELDS.len() - 1);
            assert!(left.iter().all(|c| c.0 != field), "{field:?}");
        }
        for range in [
            DateRange::LastDays(3),
            DateRange::SinceDays(0),
            DateRange::DaysAgo(1),
            DateRange::LastHours(48),
        ] {
            let filter = StudyFilter {
                study_date: Some(range),
                ..Default::default()
            };
            let form = FilterForm::from(&filter);
            assert!(form.read().is_ok_and(|f| f == filter));
            assert_eq!(conditions(&filter).len(), 1);
        }
        let mut none = form;
        FIELDS.into_iter().for_each(|f| none.clear(f));
        assert!(none == FilterForm::default());
        assert!(none.read().unwrap() == StudyFilter::default());
    }

    #[test]
    fn dates_and_days_that_are_not_finished_are_refused() {
        assert_eq!(day("2026-01-31"), Ok(Some("20260131".into())));
        assert_eq!(day(" 20260131 "), Ok(Some("20260131".into())));
        assert_eq!(day(""), Ok(None));
        for bad in ["2026-02-30", "2026-01", "31.01.2026", "2026-1-31x", "x"] {
            assert!(day(bad).is_err(), "{bad}");
        }
        assert_eq!(days("30", "Added"), Ok(Some(30)));
        assert_eq!(span("30", "Added"), Ok(Some(Span::Days(30))));
        assert_eq!(span(" 6h ", "Added"), Ok(Some(Span::Hours(6))));
        assert!(span("h", "Added").is_err() && span("6 hours", "Added").is_err());
        assert!(days("-1", "Added").is_err() && days("many", "Added").is_err());
        let mut form = FilterForm {
            dates: Dates::Between,
            from: "2026-02-01".into(),
            to: "2026-01-01".into(),
            ..Default::default()
        };
        assert!(form.read().is_err());
        form.to.clear();
        let from = |f: &str| DateRange::Between {
            from: Some(f.into()),
            to: None,
        };
        assert_eq!(form.read().unwrap().study_date, Some(from("20260201")));
        form.from.clear();
        assert_eq!(form.read().unwrap().study_date, None);
    }
}
