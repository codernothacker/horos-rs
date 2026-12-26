//! Albums and smart albums.

use super::dialog::{Asked, Dialog, choose};
use super::filter::{FilterForm, conditions, input};
use super::side::Row;
use super::split;
use super::work::Done;
use super::{Browser, icons, words};
use crate::theme;
use eframe::egui::{self, Align2, Sense, Stroke, StrokeKind, Ui, vec2};
use std::sync::Arc;
use viewer_library::{Album, AlbumId, AlbumKind, DateRange, StudyFilter, StudyId, StudyQuery};

/// Without this much room for both, the table gets all of it.
pub const ROOM: f32 = 720.0;

/// Studies that are being dragged from the table to an album.
pub struct DraggedStudies(pub Vec<StudyId>);

/// Asks for the name of a new album or of one that is there.
pub struct NameDialog {
    album: Option<AlbumId>,
    name: String,
    /// Put into the new album.
    studies: Vec<StudyId>,
    focused: bool,
}

impl NameDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading(match self.album {
            Some(_) => "Rename the album",
            None => "New album",
        });
        let entered = name_field(ui, &mut self.name, &mut self.focused);
        if !self.studies.is_empty() {
            let studies = words::studies(self.studies.len());
            ui.colored_label(theme::DIM, format!("{studies} will be in it."));
        }
        ui.add_space(8.0);
        let yes = if self.album.is_some() {
            "Rename"
        } else {
            "Create"
        };
        let ready = !self.name.trim().is_empty();
        match choose(ui, yes, ready, false, &mut true) {
            Asked::Cancel => return true,
            Asked::Open if !(entered && ready) => return false,
            _ => {}
        }
        let name = self.name.trim();
        match self.album {
            Some(album) => list.rename_album(album, name),
            None => list.create_album(name, std::mem::take(&mut self.studies)),
        }
        true
    }
}

/// Returns whether Enter was pressed in it.
fn name_field(ui: &mut Ui, name: &mut String, focused: &mut bool) -> bool {
    let label = ui.colored_label(theme::DIM, "Name");
    let width = ui.available_width();
    let field = input(ui, name, width, "").labelled_by(label.id);
    if !std::mem::replace(focused, true) {
        field.request_focus();
    }
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// The filter of a smart album.
pub struct SmartDialog {
    album: Option<AlbumId>,
    name: String,
    form: FilterForm,
    /// Matching studies. `None` while they are being counted.
    pub count: Option<Result<u32, String>>,
    counted: Option<StudyFilter>,
    focused: bool,
}

impl SmartDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading(match self.album {
            Some(_) => "Smart album",
            None => "New smart album",
        });
        ui.colored_label(
            theme::DIM,
            "It shows every study for which all of these conditions hold.",
        );
        name_field(ui, &mut self.name, &mut self.focused);
        ui.add_space(4.0);
        let overview = Arc::clone(&list.overview);
        let height = (ui.ctx().content_rect().height() - 260.0).max(80.0);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| self.form.ui(ui, &overview.modalities, true));
        let filter = self.form.read();
        if let Ok(filter) = &filter
            && self.counted.as_ref() != Some(filter)
        {
            self.counted = Some(filter.clone());
            self.count = None;
            list.count(filter.clone());
        }
        let text = match (&filter, &self.count) {
            (Err(_), _) => "Not saved while a field is wrong".to_owned(),
            (_, None) => "Counting studies".to_owned(),
            (_, Some(Ok(n)))
                if conditions(filter.as_ref().unwrap_or(&StudyFilter::default())).is_empty() =>
            {
                format!("No condition: all {} match", words::studies(*n as usize))
            }
            (_, Some(Ok(1))) => "1 study matches".to_owned(),
            (_, Some(Ok(n))) => format!("{n} studies match"),
            (_, Some(Err(e))) => format!("The studies cannot be counted: {e}"),
        };
        ui.label(text);
        ui.add_space(8.0);
        let ready = !self.name.trim().is_empty() && filter.is_ok();
        match choose(ui, "Save", ready, false, &mut true) {
            Asked::Open => return false,
            Asked::Cancel => return true,
            Asked::Yes => {}
        }
        if let Ok(filter) = filter {
            list.save_smart_album(self.album, self.name.trim(), filter);
        }
        true
    }
}

pub struct DeleteAlbum {
    id: AlbumId,
    name: String,
    smart: bool,
    focused: bool,
}

impl DeleteAlbum {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser) -> bool {
        ui.heading(format!("Delete the album \"{}\"?", self.name));
        ui.label(if self.smart {
            "Only the album and its conditions go. All studies stay in the library."
        } else {
            "Only the album goes. All of its studies stay in the library."
        });
        ui.add_space(8.0);
        match choose(ui, "Delete album", true, true, &mut self.focused) {
            Asked::Yes => {
                list.delete_album(self.id);
                true
            }
            Asked::Cancel => true,
            Asked::Open => false,
        }
    }
}

const INTERESTING: &str = "Interesting Cases";

fn default_albums() -> Vec<(String, StudyFilter)> {
    let of = |study_date| StudyFilter {
        study_date: Some(study_date),
        ..Default::default()
    };
    let added = StudyFilter {
        added_within_hours: Some(1),
        ..Default::default()
    };
    let opened = StudyFilter {
        opened_within_hours: Some(6),
        ..Default::default()
    };
    let mut albums = vec![
        ("Just Added (last hour)".to_owned(), added),
        (
            "Just Acquired (last hour)".to_owned(),
            of(DateRange::LastHours(1)),
        ),
        ("Just Opened".to_owned(), opened),
    ];
    for (day, date) in [
        ("Today", DateRange::LastDays(0)),
        ("Yesterday", DateRange::DaysAgo(1)),
    ] {
        for modality in ["MR", "CT", "US", "MG", "CR", "XA", "RF"] {
            let filter = StudyFilter {
                modalities: vec![modality.into()],
                ..of(date.clone())
            };
            albums.push((format!("{day} {modality}"), filter));
        }
    }
    let commented = StudyFilter {
        has_comment: Some(true),
        ..Default::default()
    };
    albums.push(("Cases with comments".into(), commented));
    albums
}

impl Browser {
    // Commands

    pub fn create_album(&mut self, name: &str, studies: Vec<StudyId>) {
        let name = name.to_owned();
        self.change(move |library| {
            let made = library.create_album(&name).and_then(|album| {
                library.add_to_album(album, &studies)?;
                Ok(album)
            });
            Done::AlbumMade(made.map_err(|e| e.to_string()))
        });
    }

    pub fn save_smart_album(&mut self, album: Option<AlbumId>, name: &str, filter: StudyFilter) {
        let name = name.to_owned();
        self.change(move |library| match album {
            None => {
                let made = library.create_smart_album(&name, &filter);
                Done::AlbumMade(made.map_err(|e| e.to_string()))
            }
            Some(album) => {
                let changed = library.set_album_filter(album, &filter);
                let changed = changed.and_then(|()| library.rename_album(album, &name));
                let text = |e| format!("The smart album was not changed: {e}");
                Done::Changed(changed.err().map(text))
            }
        });
    }

    /// Those that Horos makes for a new database. Albums that are there already stay as they are.
    pub fn create_default_albums(&mut self) {
        self.change(|library| {
            let make = || {
                let there = library.albums()?;
                let missing = |name: &str| !there.iter().any(|a| a.name == name);
                for (name, filter) in default_albums() {
                    if missing(&name) {
                        library.create_smart_album(&name, &filter)?;
                    }
                }
                if missing(INTERESTING) {
                    library.create_album(INTERESTING)?;
                }
                Ok(())
            };
            let failed: Result<(), viewer_library::Error> = make();
            let text = |e| format!("Not all albums were made: {e}");
            Done::Changed(failed.err().map(text))
        });
    }

    pub fn rename_album(&mut self, album: AlbumId, name: &str) {
        let name = name.to_owned();
        self.change(move |library| {
            let failed = library.rename_album(album, &name).err();
            Done::Changed(failed.map(|e| format!("The album was not renamed: {e}")))
        });
    }

    /// The album only, never its studies.
    pub fn delete_album(&mut self, album: AlbumId) {
        if self.query.album == Some(album) {
            self.show_album(None);
        }
        self.change(move |library| {
            let failed = library.delete_album(album).err();
            Done::Changed(failed.map(|e| format!("The album was not deleted: {e}")))
        });
    }

    pub fn add_to_album(&mut self, album: AlbumId, studies: Vec<StudyId>) {
        if studies.is_empty() {
            return;
        }
        self.change(move |library| {
            let failed = library.add_to_album(album, &studies).err();
            Done::Changed(failed.map(|e| format!("Nothing was added to the album: {e}")))
        });
    }

    /// Takes the selected studies out of the album that is shown.
    pub fn remove_from_album(&mut self) {
        let studies = self.selected();
        if let Some(album) = self.query.album
            && !studies.is_empty()
        {
            self.change(move |library| {
                let failed = library.remove_from_album(album, &studies).err();
                Done::Changed(failed.map(|e| format!("Nothing was taken out of the album: {e}")))
            });
        }
    }

    /// The album that is shown, when studies can be put into it by hand.
    pub(super) fn manual_album(&self) -> Option<&Album> {
        let album = self.overview.album(self.query.album?)?;
        (album.kind == AlbumKind::Manual).then_some(album)
    }

    pub(super) fn name_new_album(&mut self, studies: Vec<StudyId>) {
        self.dialog = Some(Dialog::Name(NameDialog {
            album: None,
            name: String::new(),
            studies,
            focused: false,
        }));
    }

    fn edit_name(&mut self, album: &Album) {
        self.dialog = Some(Dialog::Name(NameDialog {
            album: Some(album.id),
            name: album.name.clone(),
            studies: Vec::new(),
            focused: false,
        }));
    }

    /// Opens the editor with these conditions.
    pub fn edit_smart_album(&mut self, album: Option<AlbumId>, name: &str, filter: &StudyFilter) {
        self.dialog = Some(Dialog::Smart(Box::new(SmartDialog {
            album,
            name: name.to_owned(),
            form: filter.into(),
            count: None,
            counted: None,
            focused: false,
        })));
    }

    /// A smart album from what the list is filtered by now.
    pub fn save_filter_as_album(&mut self) {
        let filter = self.active_filter();
        self.edit_smart_album(None, "", &filter);
    }

    fn count(&mut self, filter: StudyFilter) {
        let ticket = self.next_ticket();
        self.short(move |library| {
            let query = StudyQuery {
                filter,
                limit: Some(0),
                ..StudyQuery::default()
            };
            let result = library.studies(&query).map(|page| page.total);
            Done::Count {
                ticket,
                result: result.map_err(|e| e.to_string()),
            }
        });
    }

    /// Name and number of studies of each album.
    pub fn album_list(&self) -> &[Album] {
        &self.overview.albums
    }

    // Drawing

    pub(super) fn albums(&mut self, ui: &mut Ui) {
        let overview = Arc::clone(&self.overview);
        let body = split::title(ui, ui.max_rect(), "Albums", "Albums");
        let free = ui.interact(body, ui.scope_id().with("free"), Sense::CLICK);
        free.context_menu(|ui| self.new_album_entries(ui));
        split::part(ui, body, "album-rows", |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let row = Row {
                        text: "Database",
                        spoken: "Database".into(),
                        count: None,
                        on: self.query.album.is_none(),
                        bold: true,
                        size: self.rows,
                    };
                    let all = row.ui(ui, &icons::Drive);
                    if all.clicked() {
                        self.show_album(None);
                    }
                    all.context_menu(|ui| self.new_album_entries(ui));
                    for album in &overview.albums {
                        self.album_row(ui, album);
                    }
                    if overview.albums.is_empty() && !self.overview_due && !self.overview_waits {
                        ui.add_space(6.0);
                        let hint = "Just Added, Today CT, and the others that Horos begins with";
                        let button = ui.button("Create default albums");
                        if button.on_hover_text(hint).clicked() {
                            self.create_default_albums();
                        }
                    }
                });
        });
    }

    /// For menus.
    pub(super) fn new_album_entries(&mut self, ui: &mut Ui) {
        if ui.button("Add an album…").clicked() {
            self.name_new_album(Vec::new());
        }
        let smart = ui.button("Add a smart album…");
        if smart
            .on_hover_text("It finds its studies by conditions")
            .clicked()
        {
            self.edit_smart_album(None, "", &StudyFilter::default());
        }
    }

    fn album_row(&mut self, ui: &mut Ui, album: &Album) {
        let shown = self.query.album == Some(album.id);
        let manual = album.kind == AlbumKind::Manual;
        let kind = if manual { "Album" } else { "Smart album" };
        let studies = words::studies(album.study_count as usize);
        let row = Row {
            text: &album.name,
            spoken: format!("{kind} {}, {studies}", album.name),
            count: Some(album.study_count),
            on: shown,
            bold: false,
            size: self.rows,
        };
        let row = row.ui(ui, &icons::Album(!manual));
        if row.dnd_hover_payload::<DraggedStudies>().is_some() {
            let color = if manual { theme::ACCENT } else { theme::LINE };
            let line = Stroke::new(1.0, color);
            ui.painter()
                .rect_stroke(row.rect, crate::look::radius(7.0), line, StrokeKind::Inside);
        }
        if let Some(dragged) = row.dnd_release_payload::<DraggedStudies>() {
            if manual {
                self.add_to_album(album.id, dragged.0.clone());
            } else {
                let text = "A smart album finds its studies by conditions. Nothing was added.";
                self.say(text, true);
            }
        }
        if row.clicked() {
            self.show_album(Some(album.id));
        }
        row.context_menu(|ui| {
            self.album_menu(ui, album);
            ui.separator();
            self.new_album_entries(ui);
        });
        let hint = match &album.kind {
            AlbumKind::Manual => return,
            AlbumKind::Unreadable => {
                "This smart album was made by a newer version of the program. It lists nothing."
                    .to_owned()
            }
            AlbumKind::Smart(filter) => {
                let all = conditions(filter).into_iter().map(|c| c.1);
                all.collect::<Vec<_>>().join("\n")
            }
        };
        if !hint.is_empty() {
            row.on_hover_text(hint);
        }
    }

    pub(super) fn album_menu(&mut self, ui: &mut Ui, album: &Album) {
        if let AlbumKind::Smart(filter) = &album.kind
            && ui.button("Edit conditions…").clicked()
        {
            self.edit_smart_album(Some(album.id), &album.name, filter);
        }
        if ui.button("Rename…").clicked() {
            self.edit_name(album);
        }
        if ui.button("Delete album…").clicked() {
            self.dialog = Some(Dialog::DeleteAlbum(DeleteAlbum {
                id: album.id,
                name: album.name.clone(),
                smart: album.kind != AlbumKind::Manual,
                focused: false,
            }));
        }
    }

    /// The number of dragged studies beside the pointer.
    pub(super) fn dragged(&self, ctx: &egui::Context) {
        let Some(dragged) = egui::DragAndDrop::payload::<DraggedStudies>(ctx) else {
            return;
        };
        let Some(at) = ctx.pointer_interact_pos() else {
            return;
        };
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dragged-studies"));
        let painter = ctx.layer_painter(layer);
        let text = words::studies(dragged.0.len());
        let galley = painter.layout_no_wrap(text, theme::font(theme::BODY), theme::TEXT);
        let place = Align2::LEFT_TOP.anchor_size(at + vec2(14.0, 10.0), galley.size());
        painter.rect_filled(
            place.expand2(vec2(7.0, 4.0)),
            theme::RADIUS,
            theme::SELECTED,
        );
        painter.galley(place.min, galley, theme::TEXT);
    }
}
