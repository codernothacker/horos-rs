//! The bar above the list, with the tools of Horos in its order, and the filters.

use super::filter::{conditions, modality_choices, modality_text, removable, sounds_box};
use super::tool_icons::Icon;
use super::{Browser, BrowserContext, Request, Settings, icons, split};
use crate::feature::{self, Command, FeatureTab, Kind};
use crate::look::{self, Size, Weight, widgets};
use crate::theme;
use crate::toolbar::{self, Entry, Item, Look, Place};
use crate::viewer::marked::Marked;
use eframe::egui::{self, Key, Popup, Ui, vec2};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tool {
    Import,
    Export,
    Query,
    Send,
    Anonymize,
    Burn,
    Delete,
    Viewers,
    Viewer,
    Marked,
    Report,
    Interval,
    Modality,
    Search,
    Sources,
    MetaData,
    Movie,
    Mail,
    More,
}

/// Name of the toolbar, for its sheet.
pub const TOOLBAR: &str = "studies";

/// The 4D viewer of Horos is the button "2D Viewer" here.
fn entries(filtered: [bool; 3]) -> [Entry<Tool>; 20] {
    let item = |what, key, name, place, rank, active| {
        Entry::Item(Item {
            what,
            key,
            name,
            place,
            rank,
            active,
        })
    };
    let usual = |what, key, name, rank| item(what, key, name, Place::Usual, rank, false);
    let offered = |what, key, name| item(what, key, name, Place::Offered, 1, false);
    let [interval, modality, search] = filtered;
    use Tool as T;
    [
        usual(T::Import, "import", "Import", 11),
        usual(T::Export, "export", "Export", 7),
        usual(T::Query, "query", "Query", 10),
        usual(T::Send, "send", "Send", 9),
        usual(T::Anonymize, "anonymize", "Anonymize", 3),
        usual(T::Burn, "burn", "Burn", 2),
        usual(T::Delete, "delete", "Delete", 6),
        Entry::Space,
        usual(T::Viewers, "viewers", "Viewers", 4),
        usual(T::Viewer, "viewer", "2D Viewer", 8),
        usual(T::Marked, "rois-keys", "ROIs & Keys", 1),
        usual(T::Report, "report", "Report", 7),
        item(
            T::Interval,
            "interval",
            "Time Interval",
            Place::Usual,
            5,
            interval,
        ),
        item(
            T::Modality,
            "modality",
            "Modality",
            Place::Usual,
            6,
            modality,
        ),
        item(T::Search, "search", "Search", Place::Usual, 20, search),
        offered(T::Sources, "sources", "Albums & Sources"),
        offered(T::MetaData, "meta-data", "Meta-Data"),
        offered(T::Movie, "movie", "Movie"),
        offered(T::Mail, "mail", "E-mail"),
        offered(T::More, "more", "More"),
    ]
}

/// Where the words of a search are looked for.
const SEARCHED: &str = "Patient name and ID, accession number, description, comments, physicians, \
    institution, study ID, and modality as a whole word";

impl Browser {
    /// What is sent to a node: the lines of series can be what is selected.
    pub fn sending(&self) -> Command {
        match (self.on_series, self.selection.focus()) {
            (Some(_), Some((_, study))) => {
                let series = self.series_selected.iter().map(|s| (study, *s));
                Command::SendSeries(series.collect())
            }
            _ => Command::SendStudies(self.selected()),
        }
    }

    pub(super) fn tool_bar(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        egui::Panel::top("list-tools")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6)))
            .show_separator_line(false)
            .show(ui, |ui| {
                let plain = &self.form.plain;
                let filtered = [
                    self.form.interval().is_some(),
                    !plain.modalities.is_empty(),
                    !plain.text.is_empty(),
                ];
                let mut look: Look = cx.settings.toolbar.clone();
                let changed = ui
                    .horizontal(|ui| {
                        // Not one of the tools, which the user may take away.
                        ui.spacing_mut().item_spacing.x = split::GAP;
                        let size = Size::of(ui.ctx().content_rect().size());
                        self.view_switch(ui, size, cx);
                        let entries = entries(filtered);
                        toolbar::bar(ui, size, TOOLBAR, &mut look, &entries, |ui, tool| {
                            self.tool(ui, tool, cx);
                        })
                    })
                    .inner;
                if changed {
                    cx.settings.toolbar = look;
                    cx.requests.push(Request::SaveSettings);
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
                    self.focus_search = true;
                }
                if self.show_filters {
                    ui.add_space(split::GAP);
                    let whole = ui.available_width();
                    widgets::card(ui, |ui| {
                        ui.set_width(whole - 36.0);
                        self.filter_fields(ui, cx.settings);
                    });
                }
                self.active_filters(ui);
            });
    }

    fn filter_fields(&mut self, ui: &mut Ui, settings: &mut Settings) {
        let overview = Arc::clone(&self.overview);
        if self.form.ui(ui, &overview.modalities, false) {
            self.apply_filter();
        }
        sounds_box(ui, &mut settings.sounds_alike);
    }

    /// The fields above the patients, while they are wanted.
    pub(super) fn filter_bar(&mut self, ui: &mut Ui, settings: &mut Settings) {
        if !self.show_filters {
            return;
        }
        egui::Panel::top("filter-fields")
            .frame(toolbar::frame(false))
            .show_separator_line(true)
            .show(ui, |ui| self.filter_fields(ui, settings));
    }

    fn tool(&mut self, ui: &mut Ui, tool: Tool, cx: &mut BrowserContext) {
        let some = !self.selected().is_empty();
        let (name, icon, enabled, hint) = match tool {
            Tool::Interval => return self.interval_tool(ui),
            Tool::Modality => return self.modality_tool(ui),
            Tool::Search => return self.search_tool(ui),
            Tool::Marked => return self.marked_tool(ui, some, cx),
            Tool::More => {
                let more = toolbar::button(ui, "More", Icon::More, false, "More");
                Popup::menu(&more)
                    .show(|ui| look::search::in_reach(ui, |ui| self.list_menu(ui, cx)));
                return;
            }
            Tool::Import => (
                "Import",
                Icon::Import,
                cx.importing.is_none(),
                "Import a DICOM file or folder",
            ),
            Tool::Export => (
                "Export",
                Icon::Export,
                some,
                "Export selected study/series to a DICOM folder",
            ),
            Tool::Query => (
                "Query",
                Icon::Query,
                true,
                "Query and retrieve a DICOM study from a DICOM node",
            ),
            Tool::Send => (
                "Send",
                Icon::Send,
                some,
                "Send selected study/series to a DICOM node",
            ),
            Tool::Anonymize => (
                "Anonymize",
                Icon::Anonymize,
                some,
                "Anonymize selected study/series to a DICOM folder",
            ),
            Tool::Burn => (
                "Burn",
                Icon::Burn,
                some,
                "Burn a DICOM-compatible CD or DVD",
            ),
            Tool::Delete => (
                "Delete",
                Icon::Delete,
                some && self.deleting.is_none(),
                "Delete selected images from the database",
            ),
            Tool::Viewers => (
                "Viewers",
                Icon::Viewers,
                !cx.open_studies.is_empty(),
                "Bring Viewers windows to the front",
            ),
            Tool::Viewer => (
                "2D Viewer",
                Icon::Viewer,
                some,
                "View selected study/series",
            ),
            Tool::Report => (
                "Report",
                Icon::Report,
                self.selected().len() == 1,
                "Create/Open a report for selected study",
            ),
            Tool::Sources => (
                "Albums & Sources",
                Icon::Sources,
                true,
                "Albums, Sources and Activity",
            ),
            Tool::MetaData => (
                "Meta-Data",
                Icon::MetaData,
                self.selected().len() == 1,
                "Show what the files of the selected study say",
            ),
            Tool::Movie => (
                "Movie",
                Icon::Movie,
                self.shown_series().is_some_and(|s| s.frame_count > 0),
                "Save the series of the large picture as a movie",
            ),
            Tool::Mail => (
                "E-mail",
                Icon::Mail,
                some,
                "Send pictures of the selected studies by e-mail, without patient data unless you \
                 want it",
            ),
        };
        let on = tool == Tool::Sources && cx.settings.albums;
        let button = ui.add_enabled_ui(enabled, |ui| toolbar::button(ui, name, icon, on, hint));
        let button = button.inner;
        if tool == Tool::Import {
            Popup::menu(&button)
                .show(|ui| look::search::in_reach(ui, |ui| self.import_entries(ui, cx)));
            return;
        }
        if !button.clicked() {
            return;
        }
        ui.close();
        match tool {
            Tool::Export => self.export(cx),
            Tool::Query => self.query_window(cx),
            Tool::Send => {
                let command = self.sending();
                cx.services.ask(feature::Request::To(Kind::Pacs, command));
            }
            Tool::Anonymize => self.anonymize(cx),
            Tool::Burn => self.burn(cx),
            Tool::Delete => self.delete_selection(),
            Tool::Viewers => cx.requests.push(Request::ShowViewers),
            Tool::Viewer => self.open_selection(),
            Tool::Report => {
                if let [study] = self.selected()[..] {
                    let command = Command::Reports(study);
                    cx.services.ask(feature::Request::To(Kind::Report, command));
                }
            }
            Tool::Sources => {
                cx.settings.albums ^= true;
                cx.requests.push(Request::SaveSettings);
            }
            Tool::MetaData => {
                if let [study] = self.selected()[..] {
                    cx.services.ask(crate::metadata::ask(study, None));
                }
            }
            Tool::Movie => {
                if let Some(row) = self.shown_series() {
                    cx.services.ask(crate::movie::ask(row.study, row.id));
                }
            }
            Tool::Mail => cx.services.ask(crate::mail::ask(self.selected(), None)),
            Tool::Import
            | Tool::Interval
            | Tool::Modality
            | Tool::Search
            | Tool::Marked
            | Tool::More => {}
        }
    }

    /// As in Horos: only the key images with Alt, only the images with ROIs with Shift. The
    /// menu of the button has all three.
    fn marked_tool(&mut self, ui: &mut Ui, some: bool, cx: &mut BrowserContext) {
        let held = ui.input(|i| i.modifiers);
        let marked = match held {
            _ if held.alt => Marked::Keys,
            _ if held.shift => Marked::Rois,
            _ => Marked::Both,
        };
        let hint = match marked {
            Marked::Keys => "View all key images of the selected studies",
            Marked::Rois => "View all images with ROIs of the selected studies",
            Marked::Both => {
                "View all key images and images with ROIs of the selected studies\n\
                 With Alt only key images, with Shift only images with ROIs"
            }
        };
        let button = ui.add_enabled_ui(some, |ui| {
            toolbar::button(ui, marked.short(), Icon::Marked(marked), false, hint)
        });
        let button = button.inner;
        button.context_menu(|ui| look::search::in_reach(ui, |ui| self.marked_entries(ui, cx)));
        if button.clicked() {
            ui.close();
            self.open_marked(marked, cx);
        }
    }

    pub(super) fn marked_entries(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        for marked in Marked::ALL {
            if ui.button(marked.open_text()).clicked() {
                self.open_marked(marked, cx);
            }
        }
    }

    fn open_marked(&mut self, marked: Marked, cx: &mut BrowserContext) {
        let within = match self.chosen_series()[..] {
            [series] => Some(series),
            _ => None,
        };
        let wish = Request::OpenMarked(marked, self.selected(), within);
        cx.requests.push(wish);
    }

    // What the toolbar and the menus do with the selection

    /// The series whose lines are selected, or none for the whole studies.
    pub fn chosen_series(&self) -> Vec<viewer_library::SeriesId> {
        match self.on_series {
            Some(_) => self.series_selected.iter().copied().collect(),
            None => Vec::new(),
        }
    }

    pub fn export(&mut self, cx: &BrowserContext) {
        let series = self.chosen_series();
        let command = if series.is_empty() {
            Command::Export(self.selected())
        } else {
            Command::ExportSeries(series)
        };
        cx.services.ask(feature::Request::To(Kind::Media, command));
    }

    pub(super) fn burn(&mut self, cx: &BrowserContext) {
        let command = Command::Burn(self.selected());
        cx.services.ask(feature::Request::To(Kind::Media, command));
    }

    pub(super) fn anonymize(&mut self, cx: &BrowserContext) {
        let command = Command::Anonymize(self.selected());
        cx.services.ask(feature::Request::To(Kind::Pacs, command));
    }

    pub(super) fn query_window(&mut self, cx: &BrowserContext) {
        let tab = FeatureTab(Kind::Pacs, crate::pacs::QUERY);
        cx.services.ask(feature::Request::Show(tab));
    }

    /// Asks first.
    pub fn delete_selection(&mut self) {
        match self.on_series {
            Some(_) => self.ask_delete_series(),
            None => self.ask_delete(),
        }
    }

    /// In the list of patients the field is what looks for something. Tells whether it did not
    /// have the keys yet.
    pub fn go_to_search(&mut self, ctx: &egui::Context) -> bool {
        let there = ctx.text_edit_focused() || self.focus_search;
        if self.view != super::View::Patients || self.dialog.is_some() || there {
            return false;
        }
        self.focus_search = true;
        true
    }

    pub fn begin_search(&mut self) {
        self.focus_search = true;
    }

    // Filters

    fn interval_tool(&mut self, ui: &mut Ui) {
        toolbar::group(ui, "Time Interval", |ui| {
            let now = self.form.interval();
            let shown = now.clone().unwrap_or_else(|| "No Time Limit".into());
            toolbar::popup(ui, "Time Interval", &shown, 112.0, false, |ui| {
                if ui.radio(now.is_none(), "No Time Limit").clicked() {
                    self.form.set_last(None);
                    self.apply_filter();
                }
                ui.separator();
                for (last, name) in super::filter::INTERVALS {
                    let on = now.as_deref() == Some(name);
                    if ui.radio(on, name).clicked() {
                        self.form.set_last(Some(last));
                        self.apply_filter();
                    }
                }
                ui.separator();
                if ui.button("Custom…").clicked() {
                    self.form.begin_custom_dates();
                    self.show_filters = true;
                }
            });
        });
    }

    fn modality_tool(&mut self, ui: &mut Ui) {
        toolbar::group(ui, "Modality", |ui| {
            let mut chosen = self.form.plain.modalities.clone();
            let shown = modality_text(&chosen);
            let overview = Arc::clone(&self.overview);
            toolbar::popup(ui, "Modality", &shown, 96.0, true, |ui| {
                modality_choices(ui, &mut chosen, &overview.modalities);
            });
            if chosen != self.form.plain.modalities {
                self.form.plain.modalities = chosen;
                self.apply_filter();
            }
        });
    }

    fn search_tool(&mut self, ui: &mut Ui) {
        toolbar::group(ui, "Search by All Fields", |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let mut text = self.form.plain.text.clone();
            let ground = egui::Frame::new()
                .fill(look::hovered())
                .corner_radius(look::radius(13.0))
                .inner_margin(egui::Margin::symmetric(12, 0));
            let field = egui::TextEdit::singleline(&mut text)
                .font(look::text(look::SMALL, Weight::Medium))
                .hint_text("Name, ID or description")
                .desired_width(166.0)
                .frame(ground)
                .align(egui::Align2::LEFT_CENTER)
                .min_size(vec2(0.0, 26.0));
            let line = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 26.0);
            let field = ui.add(field);
            ui.spacing_mut().interact_size.y = line;
            if field.has_focus() {
                split::frame(ui, field.rect.expand2(vec2(0.0, 1.0)));
            }
            if std::mem::take(&mut self.focus_search) {
                field.request_focus();
            }
            if field.changed() {
                self.search(&text);
            }
            field.on_hover_text(SEARCHED);
            ui.add_enabled_ui(!text.is_empty(), |ui| {
                if toolbar::cell(ui, theme::Close, false, "Clear search").clicked() {
                    self.search("");
                }
            });
            let hint = "More filters";
            if toolbar::cell(ui, icons::Funnel, self.show_filters, hint).clicked() {
                self.show_filters ^= true;
            }
        });
    }

    /// Every condition that keeps studies out of the list.
    pub(super) fn active_filters(&mut self, ui: &mut Ui) {
        let active = conditions(&self.active_filter());
        let album = self.query.album.map(|id| {
            let album = self.overview.album(id);
            album.map_or_else(String::new, |a| a.name.clone())
        });
        if active.is_empty() && album.is_none() && self.query.only.is_none() {
            return;
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(theme::DIM, "Only shown:");
            if let Some(name) = album
                && removable(ui, &format!("Album: {name}"))
            {
                self.show_album(None);
            }
            if self.query.only.is_some() && removable(ui, "What another program asked for") {
                self.show_all_again();
            }
            if active.is_empty() {
                return;
            }
            for (field, text) in &active {
                if removable(ui, text) {
                    self.form.clear(*field);
                    self.apply_filter();
                }
            }
            if active.len() > 1 && ui.small_button("Clear all").clicked() {
                self.clear_filters();
            }
            if ui.small_button("Save as smart album…").clicked() {
                self.save_filter_as_album();
            }
        });
    }
}
