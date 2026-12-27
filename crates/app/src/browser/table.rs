//! The list of studies, which open into their series. Only the visible rows are loaded and
//! drawn. Columns, their order and widths are those of Horos.

use super::albums::DraggedStudies;
use super::fit::RowSize;
use super::menus::columns_menu;
use super::outline::Line;
use super::settings::Shown;
use super::split::{self, PADDING};
use super::work::Done;
use super::{Browser, BrowserContext, PAGE, Request, View, dates, icons, words};
use crate::look::{self, DIM, INK, Weight, widgets};
use crate::theme::{self, Symbol};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, EventFilter, Key, Modifiers, Popup, Rect, Role, Sense,
    Stroke, Ui, WidgetInfo, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use viewer_library::{
    SeriesId, SeriesRow, StudyId, StudyQuery, StudyRow, StudySort, StudyStatus, display_name,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Name,
    Report,
    Lock,
    Id,
    Age,
    Accession,
    Description,
    Modality,
    Number,
    Comment,
    Status,
    StudyDate,
    Images,
    Series,
    Added,
    Opened,
    Referring,
    Institution,
    BirthDate,
    KeyImages,
    Arrived,
    Performing,
    Albums,
    Comment2,
    Comment3,
    Comment4,
}

pub struct ColumnInfo {
    pub title: &'static str,
    sort: Option<StudySort>,
    /// Points, until the user makes it wider or narrower.
    pub width: f32,
    pub(super) least: f32,
    pub text: fn(&StudyRow) -> String,
    /// Of a series, when it has something to say here.
    series: fn(&SeriesRow) -> String,
    pub(super) right: bool,
}

impl Column {
    /// Those of Horos in its order, then our own.
    pub const ALL: [Self; 26] = [
        Self::Name,
        Self::Report,
        Self::Lock,
        Self::Id,
        Self::Age,
        Self::Accession,
        Self::Description,
        Self::Modality,
        Self::Number,
        Self::Comment,
        Self::Comment2,
        Self::Comment3,
        Self::Comment4,
        Self::Status,
        Self::StudyDate,
        Self::Images,
        Self::Series,
        Self::Added,
        Self::Opened,
        Self::Referring,
        Self::Performing,
        Self::Institution,
        Self::Albums,
        Self::BirthDate,
        Self::KeyImages,
        Self::Arrived,
    ];
    /// Horos shows all it has. Here it is as many of them as there is room for, and these
    /// come first.
    pub(super) const RANKS: [Self; 24] = [
        Self::Name,
        Self::StudyDate,
        Self::Modality,
        Self::Images,
        Self::Description,
        Self::Report,
        Self::Id,
        Self::Age,
        Self::Lock,
        Self::Accession,
        Self::Series,
        Self::Added,
        Self::Status,
        Self::Comment,
        Self::Opened,
        Self::BirthDate,
        Self::Referring,
        Self::Institution,
        Self::Number,
        Self::Performing,
        Self::Albums,
        Self::Comment2,
        Self::Comment3,
        Self::Comment4,
    ];

    pub fn info(self) -> ColumnInfo {
        let column = |title, sort, width, least, text| ColumnInfo {
            title,
            sort: Some(sort),
            width,
            least,
            text,
            series: |_| String::new(),
            right: false,
        };
        use StudySort as S;
        match self {
            Self::Name => ColumnInfo {
                series: |s| or_unknown(&s.description),
                ..column("Patient name", S::PatientName, 222.0, 80.0, |r| {
                    display_name(&r.patient_name)
                })
            },
            // Not in the library, see `study_row`.
            Self::Report => ColumnInfo {
                sort: None,
                ..column("Report", S::PatientName, 76.0, 50.0, |_| String::new())
            },
            // Drawn as a mark.
            Self::Lock => column("Lock", S::Locked, 50.0, 45.0, |_| String::new()),
            Self::Id => column("Patient ID", S::PatientId, 100.0, 50.0, |r| {
                r.patient_id.clone()
            }),
            Self::Age => column("Age", S::BirthDate, 70.0, 50.0, |r| {
                dates::age(&r.patient_birth_date, &r.study_date)
            }),
            Self::Accession => column("Accession Number", S::AccessionNumber, 119.0, 50.0, |r| {
                r.accession_number.clone()
            }),
            Self::Description => ColumnInfo {
                // Without one it is empty. "unknown" would be read as a missing description.
                series: |s| s.protocol.trim().to_owned(),
                ..column("Study Description", S::Description, 155.0, 50.0, |r| {
                    r.description.clone()
                })
            },
            Self::Modality => ColumnInfo {
                series: |s| or_unknown(&s.modality),
                ..column("Modality", S::Modality, 65.0, 65.0, |r| {
                    r.modalities.join(", ")
                })
            },
            Self::Number => ColumnInfo {
                series: |s| s.series_number.map_or_else(String::new, |n| n.to_string()),
                ..column("ID", S::StudyId, 60.0, 40.0, |r| r.study_id.clone())
            },
            Self::Comment => ColumnInfo {
                series: |s| s.comment.replace('\n', " "),
                ..column("Comments", S::Comment, 100.0, 60.0, |r| {
                    r.comment.replace('\n', " ")
                })
            },
            Self::Comment2 => column("Comments 2", S::Comment2, 100.0, 60.0, |r| {
                r.more_comments[0].replace('\n', " ")
            }),
            Self::Comment3 => column("Comments 3", S::Comment3, 100.0, 60.0, |r| {
                r.more_comments[1].replace('\n', " ")
            }),
            Self::Comment4 => column("Comments 4", S::Comment4, 100.0, 60.0, |r| {
                r.more_comments[2].replace('\n', " ")
            }),
            Self::Performing => column(
                "Performing Physician",
                S::PerformingPhysician,
                120.0,
                40.0,
                |r| display_name(&r.performing_physician),
            ),
            Self::Albums => column("Albums", S::Albums, 120.0, 40.0, |r| r.albums.clone()),
            Self::Status => column("Status", S::Status, 100.0, 60.0, |r| match r.status {
                StudyStatus::Empty => String::new(),
                s => words::status(s).into(),
            }),
            Self::StudyDate => ColumnInfo {
                series: |s| dates::taken(&s.date, &s.time),
                ..column("Date Acquired", S::StudyDate, 130.0, 80.0, |r| {
                    dates::taken(&r.study_date, &r.study_time)
                })
            },
            Self::Images => ColumnInfo {
                right: true,
                series: |s| s.frame_count.max(s.image_count).to_string(),
                ..column("# im", S::ImageCount, 50.0, 50.0, |r| {
                    r.frame_count.to_string()
                })
            },
            Self::Series => ColumnInfo {
                right: true,
                ..column("# series", S::SeriesCount, 56.0, 50.0, |r| {
                    r.series_count.to_string()
                })
            },
            Self::Added => column("Date Added", S::DateAdded, 130.0, 80.0, |r| {
                dates::time(r.date_added)
            }),
            Self::Opened => column("Date Opened", S::DateOpened, 130.0, 80.0, |r| {
                r.date_opened.map_or_else(String::new, dates::time)
            }),
            Self::Referring => column(
                "Referring Physician",
                S::ReferringPhysician,
                120.0,
                40.0,
                |r| display_name(&r.referring_physician),
            ),
            Self::Institution => column("Institution", S::Institution, 120.0, 40.0, |r| {
                r.institution.clone()
            }),
            Self::BirthDate => column("Date of Birth", S::BirthDate, 90.0, 80.0, |r| {
                dates::day(&r.patient_birth_date)
            }),
            Self::KeyImages => ColumnInfo {
                sort: None,
                right: true,
                series: |s| match s.key_image_count {
                    0 => String::new(),
                    n => n.to_string(),
                },
                ..column("Key images", S::ImageCount, 78.0, 50.0, |r| {
                    match r.key_image_count {
                        0 => String::new(),
                        n => n.to_string(),
                    }
                })
            },
            // Another date than "added" for what was taken over from another program.
            Self::Arrived => ColumnInfo {
                sort: None,
                ..column("In this library since", S::DateAdded, 142.0, 80.0, |r| {
                    dates::time(r.date_arrived)
                })
            },
        }
    }
}

const UNKNOWN: &str = "unknown";
const WIDEST: f32 = 600.0;

fn or_unknown(text: &str) -> String {
    match text.trim() {
        "" => UNKNOWN.into(),
        text => text.into(),
    }
}

/// A column with its left edge and width.
struct Place {
    column: Column,
    info: ColumnInfo,
    left: f32,
    width: f32,
}

/// The columns side by side from 0. The table can be wider than its room.
fn places(shown: &[Shown]) -> Vec<Place> {
    let name = shown.iter().find(|s| s.column == Column::Name);
    let name = name.copied().unwrap_or(Column::Name.into());
    let others = shown.iter().filter(|s| s.column != Column::Name);
    let mut x = 0.0;
    let place = |s: &Shown| {
        let info = s.column.info();
        // Also when somebody has written something else into the file.
        let width = s.width.clamp(info.least, WIDEST);
        x += width;
        Place {
            column: s.column,
            info,
            left: x - width,
            width,
        }
    };
    std::iter::once(&name).chain(others).map(place).collect()
}

/// Puts a column before the one that is at this place now.
fn move_column(shown: &mut Vec<Shown>, column: Column, before: Option<Column>) {
    let Some(from) = shown.iter().position(|s| s.column == column) else {
        return;
    };
    if before == Some(column) || column == Column::Name {
        return;
    }
    let moved = shown.remove(from);
    let at = before.and_then(|b| shown.iter().position(|s| s.column == b));
    shown.insert(at.unwrap_or(shown.len()), moved);
}

/// How the selection follows the focus.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    One,
    /// From the anchor to here.
    Extend,
    /// Only the focus moves.
    Move,
}

/// What must be in sight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reveal {
    Study(u32),
    Line(u32),
}

/// For a picture of the columns that seldom have room.
pub fn more_columns() -> Vec<Shown> {
    let columns = [
        Column::Name,
        Column::StudyDate,
        Column::Number,
        Column::Performing,
        Column::Albums,
        Column::Comment2,
        Column::Comment3,
        Column::Comment4,
    ];
    columns.map(Shown::from).to_vec()
}

/// Room for the colour of a study and the triangle that opens it.
pub(super) const INDENT: f32 = 26.0;
/// All but the name, which is what one looks for.
const VALUE: Color32 = Color32::from_rgb(0xdc, 0xe1, 0xe8);
/// Size of the titles, and the room for the mark of the order beside one.
const TITLE: f32 = 12.0;
const ARROW: f32 = 12.0;

/// The width of a column that shows the whole title, also when the list is in its order.
pub(super) fn title_width(ui: &Ui, title: &str) -> f32 {
    let text = super::fit::width(ui, title, &crate::look::text(TITLE, Weight::Medium));
    // The glyphs are placed on whole pixels.
    (text + 2.0 * PADDING + ARROW + 3.0).ceil()
}

impl Browser {
    pub(super) fn table(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        self.in_place.list_had_keys = ui.memory(|m| m.has_focus(focus_id()));
        self.columns = if cx.settings.columns.is_empty() {
            let bar = ui.spacing().scroll.allocated_width();
            self.fit_columns(ui);
            self.fit.columns(ui.available_width() - bar)
        } else {
            cx.settings.columns.clone()
        };
        let places = places(&self.columns);
        let width = places.last().map_or(0.0, |p| p.left + p.width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let size = vec2(ui.available_width(), split::HEADER);
        let (header, _) = ui.allocate_exact_size(size, Sense::hover());
        let body = ui.available_rect_before_wrap();
        let mut offset = 0.0;
        if let Some(error) = &self.error {
            let title = "The study list cannot be read";
            theme::notice(ui, body, title, error, theme::ERROR);
        } else if let Some(total) = self.total {
            if total == 0 {
                self.empty(ui, body);
            } else {
                self.focus_area(ui, body, total, self.rows.height(), cx);
                offset = self.lines(ui, total, width, &places, cx);
                self.jump_note(ui, body);
            }
        }
        // After the rows, so that it moves sideways together with them.
        self.header(ui, header, offset, &places, cx);
    }

    fn empty(&self, ui: &Ui, body: Rect) {
        let (title, detail) = match () {
            _ if self.query.filter != Default::default() || self.query.only.is_some() => (
                "No study matches",
                "Conditions are active. They are listed above, and each can be removed there.",
            ),
            _ if self.manual_album().is_some() => (
                "The album is empty",
                "Drag studies from the list onto its name, or use \"Add to album\".",
            ),
            _ if self.query.album.is_some() => (
                "No study matches",
                "No study meets the conditions of this smart album.",
            ),
            _ => (
                "The library is empty",
                "Import a folder, or drop files and folders with DICOM images here.",
            ),
        };
        theme::notice(ui, body, title, detail, theme::TEXT);
    }

    /// Returns how far the rows are scrolled sideways.
    fn lines(
        &mut self,
        ui: &mut Ui,
        total: u32,
        width: f32,
        places: &[Place],
        cx: &mut BrowserContext,
    ) -> f32 {
        crate::guide::seen(ui, super::TOOLBAR, "rows", ui.available_rect_before_wrap());
        let height = ui.available_height();
        let row_height = self.rows.height();
        let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
        if let Some(reveal) = self.scroll_to.take() {
            let line = match reveal {
                Reveal::Study(index) => self.outline.line_of(index),
                Reveal::Line(line) => line,
            };
            // Only as far as needed.
            let id = ui.make_persistent_id(egui::IdSalt::new("rows"));
            let offset =
                egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |s| s.clamped_offset().y);
            let top = line as f32 * row_height;
            // The bar at the bottom lies over the last line.
            let least = top + row_height + ui.spacing().scroll.allocated_width() - height;
            area = area.vertical_scroll_offset(offset.clamp(least.max(0.0).min(top), top));
        }
        let patient = self.focused_patient();
        let now = chrono::Utc::now().timestamp();
        let lines = self.outline.lines(total);
        let mut room = ui.available_width();
        if lines as f32 * row_height > height {
            room -= ui.spacing().scroll.allocated_width();
        }
        // Rows end where the list ends, also when the columns end before.
        let width = width.max(room);
        let shown =
            area.id_salt("rows")
                .show_rows(ui, row_height, lines as usize, |ui, visible| {
                    let studies = visible.clone().filter_map(|l| {
                        let (Line::Study(i) | Line::Series(i, _)) = self.outline.at(l as u32);
                        Some(i.min(total.checked_sub(1)?))
                    });
                    let studies: Vec<u32> = studies.collect();
                    let ends = studies.first().zip(studies.last());
                    self.visible = ends.map_or((0, 0), |(a, b)| (*a, *b));
                    for line in visible {
                        let line = line as u32;
                        let row = RowInput {
                            line,
                            width,
                            places,
                            now,
                            size: self.rows,
                        };
                        match self.outline.at(line) {
                            Line::Study(index) => self.study_row(ui, index, &row, patient, cx),
                            Line::Series(index, part) => self.series_row(ui, index, part, &row, cx),
                        }
                    }
                });
        self.arrive();
        let offset = shown.state.clamped_offset();
        self.offset = offset.y;
        offset.x
    }

    /// The patient of the study with the focus, whose other studies are marked.
    fn focused_patient(&self) -> Option<(StudyId, viewer_library::PatientId)> {
        let (index, study) = self.selection.focus()?;
        let row = self.row(index).filter(|r| r.id == study)?;
        let named = !row.patient_name.trim().is_empty() || !row.patient_id.trim().is_empty();
        named.then_some((study, row.patient))
    }

    fn header(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        offset: f32,
        places: &[Place],
        cx: &mut BrowserContext,
    ) {
        let line = Stroke::new(1.0, Color32::from_white_alpha(0x14));
        ui.painter()
            .hline(rect.x_range(), rect.bottom() - 0.5, line);
        // Where a column ends is seen when somebody could move it.
        let with_ends = ui.rect_contains_pointer(rect);
        let whole = ui.interact(rect, ui.scope_id().with("header"), Sense::CLICK);
        whole.context_menu(|ui| columns_menu(ui, &self.columns, &self.fit, cx));
        let painter = ui.painter_at(rect);
        let mut dropped = None;
        for Place {
            column,
            info,
            left,
            width,
        } in places
        {
            let at = pos2(rect.left() + left - offset, rect.top());
            let cell = Rect::from_min_size(at, vec2(*width, rect.height()));
            if !cell.intersects(rect) {
                continue;
            }
            let id = ui.scope_id().with(info.title);
            let response = ui.interact(cell.intersect(rect), id, Sense::click_and_drag());
            response.widget_info(|| match info.sort {
                Some(_) => {
                    WidgetInfo::labeled(Role::Button, true, format!("Sort by {}", info.title))
                }
                None => WidgetInfo::labeled(Role::Label, true, info.title),
            });
            response.context_menu(|ui| columns_menu(ui, &self.columns, &self.fit, cx));
            let sorted = info.sort == Some(self.query.sort) && *column != Column::Age;
            let marked = sorted || response.has_focus();
            let color = if marked || (response.hovered() && info.sort.is_some()) {
                INK
            } else {
                DIM
            };
            let arrow = if sorted { ARROW } else { 0.0 };
            let room = width - 2.0 * PADDING - arrow;
            let galley = widgets::line(ui, info.title, TITLE, Weight::Medium, color, room);
            let text = galley.size();
            if galley.elided {
                response.clone().on_hover_text(info.title);
            }
            let start = if info.right {
                cell.right() - PADDING - text.x - arrow
            } else {
                cell.left() + PADDING
            };
            painter.galley(pos2(start, cell.center().y - text.y / 2.0), galley, color);
            if with_ends {
                let line = Stroke::new(1.0, Color32::from_white_alpha(0x40));
                painter.vline(cell.right() - 0.5, cell.y_range().shrink(5.0), line);
            }
            if sorted {
                let c = pos2(start + text.x + 9.0, cell.center().y);
                let d = if self.query.descending { 1.0 } else { -1.0 };
                let points = vec![
                    c + vec2(-3.5, -2.0 * d),
                    c + vec2(3.5, -2.0 * d),
                    c + vec2(0.0, 2.5 * d),
                ];
                let mark = egui::Shape::convex_polygon(points, INK, Stroke::NONE);
                painter.add(mark);
            }
            if response.clicked()
                && let Some(sort) = info.sort
            {
                self.sort(sort);
                self.save_order(cx.settings);
                cx.requests.push(Request::SaveSettings);
            }
            if *column != Column::Name
                && let Some(at) = response.interact_pointer_pos()
                && (response.dragged() || response.drag_stopped())
            {
                let x = at.x - rect.left() + offset;
                let under = places.iter().find(|p| p.left + p.width / 2.0 > x);
                let under = under.map(|p| match p.column {
                    Column::Name => places.get(1).map_or(*column, |p| p.column),
                    column => column,
                });
                if response.drag_stopped() {
                    dropped = Some((*column, under));
                }
                let end = places.last().map_or(0.0, |p| p.left + p.width);
                let mark = places.iter().find(|p| Some(p.column) == under);
                let mark = rect.left() + mark.map_or(end, |p| p.left) - offset;
                let stroke = Stroke::new(2.0, INK);
                painter.vline(mark, rect.y_range(), stroke);
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            }
        }
        // They become the choice of the user with the first change.
        let mut chosen = self.columns.clone();
        let mut changed = false;
        // After the titles, because they lie over their ends.
        for p in places {
            let x = rect.left() + p.left + p.width - offset;
            let grab = Rect::from_x_y_ranges(x - 4.0..=x + 4.0, rect.y_range());
            if !grab.intersects(rect) {
                continue;
            }
            let id = ui.scope_id().with(("width", p.info.title));
            let sense = Sense::click_and_drag();
            let edge = ui.interact(grab.intersect(rect), id, sense);
            let edge = edge.on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
            let Some(shown) = chosen.iter_mut().find(|s| s.column == p.column) else {
                continue;
            };
            if edge.dragged() {
                shown.width = (p.width + edge.drag_delta().x).clamp(p.info.least, WIDEST);
                changed = true;
            }
            if edge.double_clicked() {
                shown.width = self.fit.width(p.column).min(WIDEST);
                changed = true;
            }
            if edge.drag_stopped() || edge.double_clicked() {
                cx.requests.push(Request::SaveSettings);
            }
        }
        if let Some((column, before)) = dropped {
            move_column(&mut chosen, column, before);
            changed = true;
            cx.requests.push(Request::SaveSettings);
        }
        if changed {
            cx.settings.columns = chosen;
        }
    }

    fn study_row(
        &mut self,
        ui: &mut Ui,
        index: u32,
        input: &RowInput,
        patient: Option<(StudyId, viewer_library::PatientId)>,
        cx: &mut BrowserContext,
    ) {
        let (rect, response) = input.allocate(ui);
        let Some(row) = self.row(index) else {
            // Rows of the old list are not mixed with those of the new one.
            if self.settled() {
                self.want_page(index / PAGE, cx.services);
            }
            let bar = Rect::from_min_size(rect.min + vec2(PADDING, 8.0), vec2(120.0, 6.0));
            ui.painter().rect_filled(bar, 3.0, look::hovered());
            return;
        };
        let study = row.id;
        let selected = self.selection.contains(study) && self.on_series.is_none();
        let focused = self.selection.focus().is_some_and(|f| f.1 == study);
        let report = cx.reports.of(row);
        let cell = |p: &Place| match p.column {
            Column::Report => report.to_owned(),
            Column::Name if self.names_hidden => NAME_HIDDEN.to_owned(),
            _ => (p.info.text)(row),
        };
        let cells: Vec<String> = input.places.iter().map(cell).collect();
        let (locked, clash) = (row.locked, row.conflict_count > 0);
        let (merged, patients) = (row.merged_count, row.merged_patients);
        let akin = patient.is_some_and(|(this, p)| this != study && p == row.patient);
        let several = row.series_count > 0;
        let age = dates::since(&row.study_date, &row.study_time, input.now);
        let fresh = icons::Fresh::of(age, input.now - row.date_arrived);
        response.widget_info(|| {
            let mut text = cells.join(", ");
            for (on, mark) in [(locked, ", locked"), (clash, ", needs a decision")] {
                text += if on { mark } else { "" };
            }
            if merged > 0 {
                text += &merged_words(merged, patients);
            }
            WidgetInfo::selected(Role::Button, true, selected, text)
        });
        split::ground(ui, rect, selected, response.hovered());
        if focused && (self.selection.len() != 1 || !self.selection.contains(study)) {
            split::frame(ui, rect);
        }
        // The studies of one patient have the colours that they have beside the list.
        let color = self.color_of(study).filter(|_| akin || focused);
        let open = self.outline.is_open(study);
        for (i, place) in input.places.iter().enumerate() {
            let Some(whole) = input.cell(ui, rect, place) else {
                continue;
            };
            let mut cell = whole.shrink2(vec2(PADDING, 0.0));
            if place.column == Column::Lock {
                let center = pos2(cell.left() + 6.0, cell.center().y);
                let on = if locked { INK } else { DIM };
                icons::Check(locked).draw(ui.painter(), center, on);
                continue;
            }
            if place.column == Column::Name {
                if let Some(color) = color {
                    let center = pos2(whole.left() + 7.0, whole.center().y);
                    ui.painter().circle_filled(center, 3.5, color);
                }
                if several {
                    let center = pos2(whole.left() + 18.0, whole.center().y);
                    icons::Triangle(open).draw(ui.painter(), center, DIM);
                }
                cell.min.x = whole.left() + INDENT;
                // Before the name, so that they do not cut its end.
                let mut mark = |icon: &dyn Symbol, color| {
                    let center = pos2(cell.left() + 5.0, cell.center().y);
                    icon.draw(ui.painter(), center, color);
                    cell.min.x += 14.0;
                };
                if clash {
                    mark(&icons::Attention, look::WARN);
                } else if let Some(fresh) = fresh {
                    mark(&fresh, INK);
                }
                if locked && !input.places.iter().any(|p| p.column == Column::Lock) {
                    mark(&icons::Lock, DIM);
                }
                if merged > 0 {
                    mark(&icons::Merged, if patients { look::WARN } else { INK });
                }
            }
            let text = cells[i].as_str();
            let (weight, color) = match place.column {
                Column::Name => (Weight::Semi, INK),
                _ => (Weight::Medium, if selected { INK } else { VALUE }),
            };
            let info = &place.info;
            let on_page = self.pages.get(&(index / PAGE)).map_or(&[][..], |p| p);
            let others =
                (on_page.iter()).filter(|_| may_be_cut(place.column) && !self.names_hidden);
            let others: Vec<String> = others.map(|r| (info.text)(r)).collect();
            let size = input.size.text();
            let galley = told_line(ui, text, &others, (size, weight, color), cell.width());
            draw_text(ui, galley, cell, info.right, color);
        }
        // Over the row, because they lie on it.
        let mut handled = false;
        for place in input.places {
            let Some(whole) = input.cell(ui, rect, place) else {
                continue;
            };
            let id = response.id.with(place.info.title);
            if place.column == Column::Name && several {
                let grip = whole.with_max_x(whole.left() + INDENT);
                let grip = ui.interact(grip.intersect(ui.clip_rect()), id, Sense::CLICK);
                let what = if open { "Hide series" } else { "Show series" };
                grip.widget_info(|| {
                    let text = format!("{what} of study {}", index + 1);
                    WidgetInfo::labeled(Role::Button, true, text)
                });
                if grip.clicked() {
                    self.set_open(index, study, !open);
                }
                handled |= grip.contains_pointer();
            }
            if place.column == Column::Lock {
                let left = whole.left() + PADDING - 2.0;
                let check = Rect::from_x_y_ranges(left..=left + 16.0, whole.y_range());
                let check = ui.interact(check.intersect(ui.clip_rect()), id, Sense::CLICK);
                check.widget_info(|| {
                    let text = format!("Lock of study {}", index + 1);
                    WidgetInfo::selected(Role::CheckBox, true, locked, text)
                });
                if check.clicked() {
                    self.lock_one(study, !locked);
                }
                handled |= check.contains_pointer();
                check.on_hover_text("A locked study cannot be deleted");
            }
        }
        let cells: Vec<(Column, Rect)> = input
            .places
            .iter()
            .filter_map(|p| Some((p.column, input.cell(ui, rect, p)?)))
            .collect();
        if !handled {
            let was_alone = self.is_alone(study);
            self.row_input(ui, &response, index, study, cx);
            self.second_click(ui, &response, study, was_alone, &cells);
        }
        self.in_place_ui(ui, study, &cells);
    }

    fn series_row(
        &mut self,
        ui: &mut Ui,
        index: u32,
        part: usize,
        input: &RowInput,
        cx: &mut BrowserContext,
    ) {
        let (rect, response) = input.allocate(ui);
        let Some(study) = self.row(index).map(|r| r.id) else {
            return;
        };
        let Some(series) = self.outline.series(study).get(part) else {
            return;
        };
        let id = series.id;
        let can_open = series.frame_count > 0 && !crate::roi::is_roi_series(series);
        let on = self.on_series.is_some() && self.series_selected.contains(&id);
        let cells: Vec<String> = input
            .places
            .iter()
            .map(|p| (p.info.series)(series))
            .collect();
        response.widget_info(|| {
            let text = format!("Series {}", cells.join(", "));
            WidgetInfo::selected(Role::Button, true, on, text)
        });
        split::ground(ui, rect, on, response.hovered());
        let small = input.size.text() - 1.0;
        for (text, place) in cells.iter().zip(input.places) {
            let Some(cell) = input.cell(ui, rect, place) else {
                continue;
            };
            let mut cell = cell.shrink2(vec2(PADDING, 0.0));
            if place.column == Column::Name {
                cell.min.x += INDENT + 14.0;
            }
            let known = *text != UNKNOWN;
            let color = if known { VALUE } else { DIM };
            let others: Vec<String> = match place.column {
                Column::Name => {
                    let all = self.outline.series(study).iter();
                    all.map(|s| (place.info.series)(s)).collect()
                }
                _ => Vec::new(),
            };
            let look = (small, Weight::Medium, color);
            let galley = told_line(ui, text, &others, look, cell.width());
            draw_text(ui, galley, cell, place.info.right, color);
        }
        let modifiers = ui.input(|i| i.modifiers);
        if response.clicked() {
            ui.memory_mut(|m| m.request_focus(focus_id()));
            self.select_series(index, study, id, modifiers.command);
        }
        if response.secondary_clicked() && !on {
            self.select_series(index, study, id, false);
        }
        if response.double_clicked() && modifiers.is_none() && can_open {
            self.open(study, Some(id), &mut cx.requests);
        }
        response.context_menu(|ui| look::search::in_reach(ui, |ui| self.series_actions(ui, cx)));
    }

    /// Of a study that is open in the list.
    pub fn series_of(&self, study: StudyId) -> &[SeriesRow] {
        self.outline.series(study)
    }

    /// Opens or closes a study in the list.
    pub fn set_open(&mut self, index: u32, study: StudyId, open: bool) {
        if open {
            self.outline.open(index, study);
        } else {
            self.outline.close(study);
            if self.on_series.is_some() && self.selection.focus().is_some_and(|f| f.1 == study) {
                self.select(index, study);
            }
        }
    }

    /// The line of a series is selected instead of its study. With `add` it may be one of
    /// several of the same study.
    pub fn select_series(&mut self, index: u32, study: StudyId, series: SeriesId, add: bool) {
        let add = add && self.on_series.is_some() && self.selection.ids() == [study];
        if !add {
            self.select(index, study);
            self.series_selected.clear();
        }
        if self.series_selected.remove(&series) {
            self.on_series = self.series_selected.last().copied();
            self.looked = self.on_series;
            if self.on_series.is_none() {
                self.select(index, study);
            }
        } else {
            self.series_selected.insert(series);
            self.on_series = Some(series);
            self.looked = Some(series);
        }
    }

    pub(super) fn row_input(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        index: u32,
        study: StudyId,
        cx: &mut BrowserContext,
    ) {
        let modifiers = ui.input(|i| i.modifiers);
        if response.clicked() {
            ui.memory_mut(|m| m.request_focus(focus_id()));
            if modifiers.shift {
                self.select_to(index, modifiers.command);
            } else if modifiers.command {
                self.toggle(index, study);
            } else {
                self.select(index, study);
            }
        }
        if (response.secondary_clicked() || response.drag_started())
            && !self.selection.contains(study)
        {
            self.select(index, study);
        }
        if response.drag_started() {
            response.dnd_set_drag_payload(DraggedStudies(self.selected()));
        }
        if response.double_clicked() && !modifiers.command && !modifiers.shift {
            self.open(study, None, &mut cx.requests);
        }
        response.context_menu(|ui| look::search::in_reach(ui, |ui| self.actions(ui, cx)));
    }

    // Selection

    pub fn toggle(&mut self, index: u32, study: StudyId) {
        self.leave_series();
        self.selection.toggle(index, study);
        self.show_series_of_focus();
    }

    /// Everything from the last click to here, also what is not loaded yet.
    pub fn select_to(&mut self, index: u32, add: bool) {
        self.leave_series();
        let from = self.selection.anchor();
        self.select_range(from.min(index), from.max(index), add);
        self.move_focus(index);
    }

    pub fn select_all(&mut self) {
        if let Some(last) = self.total.and_then(|n| n.checked_sub(1)) {
            self.select_range(0, last, false);
        }
    }

    fn select_range(&mut self, first: u32, last: u32, add: bool) {
        let loaded: Option<Vec<StudyId>> = (first..=last).map(|i| Some(self.row(i)?.id)).collect();
        // What is shown may still be the answer to an older question.
        if let Some(ids) = loaded.filter(|_| self.settled()) {
            self.selection.range(ids, add);
            return;
        }
        let generation = self.generation;
        let query = StudyQuery {
            offset: first,
            limit: Some(last - first + 1),
            ..self.asked()
        };
        self.long(move |library| {
            let page = library.studies(&query).map_err(|e| e.to_string());
            Done::Range {
                generation,
                add,
                result: page.map(|p| p.rows.iter().map(|r| r.id).collect()),
            }
        });
    }

    fn move_focus(&mut self, index: u32) {
        self.leave_series();
        match self.row(index).map(|r| r.id) {
            Some(study) => {
                self.selection.move_to(index, study);
                self.show_series_of_focus();
            }
            None => self.go_to = Some((index, Reach::Move)),
        }
    }

    /// Goes to a place in the list that may not be loaded yet.
    fn go(&mut self, index: u32, reach: Reach) {
        self.reveal(index);
        if reach == Reach::Extend {
            self.select_to(index, false);
        } else {
            self.go_to = Some((index, reach));
            self.arrive();
        }
    }

    /// The place that the keys went to is loaded now.
    pub(super) fn arrive(&mut self) {
        if let Some((index, reach)) = self.go_to
            && let Some(study) = self.row(index).map(|r| r.id)
        {
            self.go_to = None;
            match reach {
                Reach::One => self.select(index, study),
                Reach::Extend | Reach::Move => self.move_focus(index),
            }
        }
    }

    // Keys

    /// The table as one widget that can have the focus.
    pub(super) fn focus_area(
        &mut self,
        ui: &mut Ui,
        body: Rect,
        total: u32,
        row: f32,
        cx: &mut BrowserContext,
    ) {
        let area = ui.interact(body, focus_id(), Sense::focusable_noninteractive());
        area.widget_info(|| WidgetInfo::labeled(Role::Unknown, true, "List of studies"));
        let arrows = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            tab: false,
            escape: false,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(focus_id(), arrows));
        let focus = ui.memory(|m| m.focused());
        let typing = ui.ctx().text_edit_focused();
        // Keys belong to a button or menu that has the focus. The search field keeps its own
        // too, but one can type, go down and open.
        let elsewhere = focus.is_some_and(|f| f != focus_id()) && !typing;
        // Such as the one for sending, which is not one of the list.
        let covered = ui.memory(|m| m.top_modal_layer().is_some());
        let covered = covered || self.dialog.is_some() || Popup::is_any_open(ui.ctx());
        if !cx.keys || elsewhere || covered || self.in_place.is_writing() {
            return;
        }
        let page = (body.height() / row).max(2.0) as u32 - 1;
        self.move_keys(ui, total, page, typing);
        let pressed = |modifiers, key| ui.input_mut(|i| i.consume_key(modifiers, key));
        if (self.selection.focus().is_some() || typing) && pressed(Modifiers::NONE, Key::Enter) {
            self.open_selection();
        }
        if typing {
            return;
        }
        self.letters(ui);
        if self.view == View::Table && pressed(Modifiers::NONE, Key::F2) {
            self.write_comment();
        }
        if pressed(Modifiers::COMMAND, Key::A) {
            self.select_all();
        }
        if let Some((index, study)) = self.selection.focus() {
            if pressed(Modifiers::COMMAND, Key::Space) {
                self.toggle(index, study);
            } else if pressed(Modifiers::NONE, Key::Space) {
                // As in Horos, once it is selected.
                match self.selection.ids() == [study] {
                    true => self.toggle_play(),
                    false => self.select(index, study),
                }
            }
        }
        if self.view == View::Patients {
            // In time, as on the line.
            for (key, by) in [(Key::ArrowLeft, 1), (Key::ArrowRight, -1)] {
                if pressed(Modifiers::NONE, key) {
                    self.step_in_time(by);
                }
            }
        } else if let Some((index, study)) = self.selection.focus() {
            if pressed(Modifiers::NONE, Key::ArrowRight) {
                self.set_open(index, study, true);
            } else if pressed(Modifiers::NONE, Key::ArrowLeft) {
                if self.on_series.is_some() {
                    self.reveal(index);
                    self.select(index, study);
                } else {
                    self.set_open(index, study, false);
                }
            }
        }
        // Both, as in Horos. It asks before anything is deleted.
        if pressed(Modifiers::NONE, Key::Delete) || pressed(Modifiers::NONE, Key::Backspace) {
            match self.on_series {
                Some(_) => self.ask_delete_series(),
                None => self.ask_delete(),
            }
        }
        self.menu_key(ui);
    }

    /// The line that the keys start from.
    fn key_line(&self) -> Option<u32> {
        let index = self.selection.place()?;
        let below = self.selection.focus().zip(self.on_series);
        let below = below.and_then(|((_, study), series)| {
            let rows = self.outline.series(study).iter();
            rows.map(|r| r.id).position(|id| id == series)
        });
        Some(self.outline.line_of(index) + below.map_or(0, |i| i as u32 + 1))
    }

    /// Goes to a line of the list: a study, or a series of an open one.
    fn go_to_line(&mut self, from: u32, line: u32, reach: Reach) {
        match self.outline.at(line) {
            Line::Study(index) => self.go(index, reach),
            Line::Series(index, part) if reach == Reach::One => {
                let study = self.row(index).map(|r| r.id);
                let series = study.and_then(|s| self.outline.series(s).get(part));
                if let (Some(study), Some(series)) = (study, series.map(|s| s.id)) {
                    self.select_series(index, study, series, false);
                    self.scroll_to = Some(Reveal::Line(line));
                }
            }
            // Only whole studies are selected together.
            Line::Series(index, _) => {
                let last = self.total.unwrap_or(1).saturating_sub(1);
                let next = u32::from(line > from);
                self.go((index + next).min(last), reach);
            }
        }
    }

    fn move_keys(&mut self, ui: &Ui, total: u32, page: u32, typing: bool) {
        let last = self.outline.lines(total) - 1;
        let at = self.key_line();
        let from = at.unwrap_or(0).min(last);
        let to = |key| match key {
            Key::ArrowDown if at.is_none() => 0,
            Key::ArrowDown => (from + 1).min(last),
            Key::ArrowUp => from.saturating_sub(1),
            Key::PageDown => (from + page).min(last),
            Key::PageUp => from.saturating_sub(page),
            Key::End => last,
            _ => 0,
        };
        let keys = [
            Key::ArrowDown,
            Key::ArrowUp,
            Key::PageDown,
            Key::PageUp,
            Key::End,
            Key::Home,
        ];
        // These two mean something else in a text.
        let keys = if typing { &keys[..4] } else { &keys[..] };
        for key in keys {
            // More modifiers first, because fewer match as well.
            for (modifiers, reach) in [
                (Modifiers::SHIFT, Reach::Extend),
                (Modifiers::COMMAND, Reach::Move),
                (Modifiers::NONE, Reach::One),
            ] {
                if ui.input_mut(|i| i.consume_key(modifiers, *key)) {
                    self.go_to_line(from, to(*key), reach);
                    return;
                }
            }
        }
    }
}

pub(super) const NAME_HIDDEN: &str = "Name hidden";

pub(super) fn focus_id() -> egui::Id {
    egui::Id::unique("list-of-studies")
}

/// What all visible lines have in common, and which one it is.
struct RowInput<'a> {
    line: u32,
    width: f32,
    places: &'a [Place],
    now: i64,
    size: RowSize,
}

impl RowInput<'_> {
    /// The whole line, and an answer to the mouse on the part that can be seen.
    fn allocate(&self, ui: &mut Ui) -> (Rect, egui::Response) {
        let (_, rect) = ui.allocate_space(vec2(self.width, self.size.height()));
        let seen = rect.intersect(ui.clip_rect());
        // The table has the focus of the keyboard, not every row.
        let id = ui.scope_id().with(("line", self.line));
        (rect, ui.interact(seen, id, Sense::CLICK | Sense::DRAG))
    }

    fn cell(&self, ui: &Ui, row: Rect, place: &Place) -> Option<Rect> {
        let at = pos2(row.left() + place.left, row.top());
        let cell = Rect::from_min_size(at, vec2(place.width, self.size.height()));
        ui.is_rect_visible(cell).then_some(cell)
    }
}

/// Columns whose texts can be long and have to be told apart.
fn may_be_cut(column: Column) -> bool {
    matches!(column, Column::Name | Column::Id | Column::Description)
}

/// One line. When it has to be cut it is not like one of the `others`, which stand there too.
fn told_line(
    ui: &Ui,
    text: &str,
    others: &[String],
    (size, weight, color): (f32, Weight, Color32),
    room: f32,
) -> std::sync::Arc<egui::Galley> {
    let whole = widgets::line(ui, text, size, weight, color, room);
    if !whole.elided || others.is_empty() {
        return whole;
    }
    let font = look::text(size, weight);
    let width = |t: &str| super::fit::width(ui, t, &font) + 2.0;
    let short = super::fit::short(text, room, width, others.iter().map(String::as_str));
    widgets::line(ui, &short, size, weight, color, room)
}

fn draw_text(
    ui: &Ui,
    galley: std::sync::Arc<egui::Galley>,
    cell: Rect,
    right: bool,
    color: egui::Color32,
) {
    let align = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let place = align.align_size_within_rect(galley.size(), cell);
    ui.painter().galley(place.min, galley, color);
}

/// Said after the values of a merged study.
pub(super) fn merged_words(n: u32, patients: bool) -> String {
    let with = if patients {
        " of different patients"
    } else {
        ""
    };
    format!(", {} merged into it{with}", words::studies(n as usize))
}

#[cfg(test)]
mod tests {
    use super::super::fit::Fit;
    use super::*;

    #[test]
    fn columns_lie_side_by_side_and_the_name_is_first() {
        let shown = |c: &[Column]| c.iter().map(|c| Shown::from(*c)).collect::<Vec<_>>();
        for chosen in [&Column::ALL[..], &[], &[Column::Added, Column::Name]] {
            let p = places(&shown(chosen));
            assert_eq!((p[0].column, p[0].left), (Column::Name, 0.0));
            let mut x = 0.0;
            for p in &p {
                assert!(p.left == x && p.width == p.info.width);
                x += p.width;
            }
        }
        let wrong = Shown {
            column: Column::Id,
            width: f32::NAN,
        };
        assert_eq!(places(&[wrong]).len(), 2);
    }

    #[test]
    fn as_many_columns_as_there_is_room_for() {
        use Column as C;
        let columns = |room| Fit::default().columns(room);
        let width = |s: &[Shown]| s.iter().map(|s| s.width).sum::<f32>();
        for room in (172..2200).step_by(7) {
            let shown = columns(room as f32);
            assert!(width(&shown) <= room as f32 && shown[0].column == C::Name);
        }
        // The list of a window of 1000 points, next to the albums and the history.
        let narrow: Vec<C> = columns(600.0).iter().map(|s| s.column).collect();
        let wanted = [
            C::Name,
            C::Report,
            C::Description,
            C::Modality,
            C::StudyDate,
            C::Images,
        ];
        assert_eq!(narrow, wanted);
        let wide = columns(4000.0);
        assert_eq!(wide.len(), Column::RANKS.len());
        assert!(wide.iter().all(|s| s.width == s.column.info().width));
    }

    #[test]
    fn columns_are_moved() {
        use Column as C;
        let mut shown = [C::Name, C::Id, C::Age, C::Status]
            .map(Shown::from)
            .to_vec();
        let now = |s: &[Shown]| s.iter().map(|s| s.column).collect::<Vec<_>>();
        move_column(&mut shown, C::Status, Some(C::Id));
        assert_eq!(now(&shown), [C::Name, C::Status, C::Id, C::Age]);
        move_column(&mut shown, C::Status, None);
        assert_eq!(now(&shown), [C::Name, C::Id, C::Age, C::Status]);
        move_column(&mut shown, C::Id, Some(C::Id));
        move_column(&mut shown, C::Name, None);
        move_column(&mut shown, C::Added, None);
        assert_eq!(now(&shown), [C::Name, C::Id, C::Age, C::Status]);
    }
}
