//! The menu bar, with the menus of Horos in their order. Its words are kept where the function
//! is the same. What this program does not have is not there; what does not apply now is grey.

use super::{App, Shelf, Tab};
use crate::browser::{Browser, BrowserContext, Request, TOOLBAR};
use crate::feature::{self, Command, FeatureTab, Kind, Planes};
use crate::keys::{self, Scope};
use crate::look::search::{self, Answer, Search};
use crate::tasks::Message;
use crate::viewer::{StudyView, ViewContext, ViewId, ViewRequest};
use crate::{arrange, documents, made, mail, metadata, movie, pacs, plugins, theme, toolbar, web};
use eframe::egui::{self, Button, Margin, MenuBar, Ui, ViewportCommand, ViewportId};
use viewer_library::{ImageId, SeriesId, StudyId};

/// Works in every window.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    ShowDatabase,
    Import,
    Send,
    Route,
    ShareWeb,
    Mail,
    Export,
    Movie,
    Jpeg,
    Png,
    Tiff,
    Raw,
    Capture,
    CaptureKey,
    CaptureMarked,
    Copy,
    CopyNamed,
    ShowFile,
    MetaData,
    Documents,
    Burn,
    Anonymize,
    Delete,
    CloseWindow,
    Print,
    Report,
    Query,
    QueryPatient,
    Minimize,
    CloseAll,
    SaveWorkspace,
    LoadWorkspace,
    Settings,
}

impl Act {
    /// In [`keys::actions`], where the keys are those of Horos with Ctrl instead of Cmd.
    const KEYS: [(Self, &str); 30] = [
        (Self::ShowDatabase, "database"),
        (Self::Import, "import"),
        (Self::Query, "query"),
        (Self::Send, "send"),
        (Self::Route, "route"),
        (Self::ShareWeb, "share_web"),
        (Self::Export, "export"),
        (Self::Movie, "movie"),
        (Self::Jpeg, "jpeg"),
        (Self::Png, "png"),
        (Self::Tiff, "tiff"),
        (Self::Capture, "dicom.picture"),
        (Self::CaptureKey, "dicom.key"),
        (Self::CaptureMarked, "dicom.marked"),
        (Self::Copy, "copy"),
        (Self::CopyNamed, "copy.named"),
        (Self::ShowFile, "show_file"),
        (Self::Mail, "mail"),
        (Self::Burn, "burn"),
        (Self::Anonymize, "anonymize"),
        (Self::Print, "print"),
        (Self::Report, "report"),
        (Self::MetaData, "meta_data"),
        (Self::Documents, "documents"),
        (Self::SaveWorkspace, "workspace.save"),
        (Self::LoadWorkspace, "workspace.load"),
        (Self::Settings, "settings"),
        (Self::Minimize, "minimize"),
        (Self::CloseWindow, "close"),
        (Self::CloseAll, "close_all"),
    ];
}

/// The ways to see a series as a volume.
const VOLUME: [&str; 6] = [
    "3D MPR",
    "3D Curved-MPR",
    "2D Orthogonal MPR",
    "3D MIP",
    "3D Volume Rendering",
    "3D Endoscopy",
];

/// What the menus are about: the tab in front of the window that they are in.
#[derive(Clone, Copy)]
struct Front {
    tab: Option<Tab>,
    view: Option<ViewId>,
    own_window: bool,
}

impl Front {
    fn is_list(self) -> bool {
        self.tab == Some(Tab::Studies)
    }

    /// A window for volumes, which prints its own pictures and not the images of the study.
    fn pictures(self) -> Option<FeatureTab> {
        match self.tab {
            Some(Tab::Feature(tab @ FeatureTab(Kind::Mpr | Kind::Cpr | Kind::Volume3d, _))) => {
                Some(tab)
            }
            _ => None,
        }
    }
}

fn keyed(text: &str, id: &str) -> Button<'static> {
    let button = Button::new(text.to_owned());
    match keys::of(id).as_str() {
        "" => button,
        keys => button.shortcut_text(search::own_key(keys)),
    }
}

/// Where the keys of a tab belong.
pub(super) fn scope(tab: Option<Tab>) -> Scope {
    match tab {
        Some(Tab::Studies) => Scope::List,
        Some(Tab::View(_)) => Scope::Viewer,
        Some(Tab::Feature(FeatureTab(Kind::Mpr, _))) => Scope::Mpr,
        Some(Tab::Feature(FeatureTab(Kind::Cpr, _))) => Scope::Cpr,
        Some(Tab::Feature(FeatureTab(Kind::Volume3d, _))) => Scope::Volume3d,
        Some(Tab::Feature(_)) | None => Scope::Everywhere,
    }
}

impl App {
    /// The keys, the command search and, when it is wanted, the menu bar. With `own_window` for
    /// a tab that has a native window, and `covered` for one that covers the screen.
    pub(super) fn menu_bar(
        &mut self,
        ui: &mut Ui,
        tab: Option<Tab>,
        own_window: bool,
        covered: bool,
    ) {
        let view = match tab {
            Some(Tab::View(id)) if self.views.contains_key(&id.0) => Some(id),
            _ => None,
        };
        let front = Front {
            tab,
            view,
            own_window,
        };
        let window = ui.ctx().viewport_id();
        self.handout.ui(ui.ctx(), &self.tasks);
        let asks = self.closing.is_some() || self.browser.asks() || self.handout.asks();
        if covered {
            let search = |a: &keys::Action| a.id == "search";
            if !asks && !keys::take_everywhere(ui, scope(tab), search).is_empty() {
                self.begin_search(window, front);
            }
            self.search_ui(ui.ctx(), front);
            return;
        }
        self.follow_alt(ui.ctx());
        if !self.settings.program.menu_bar && self.menu_window != Some(window) {
            if !asks {
                self.menu_keys(ui, front);
            }
            self.search_ui(ui.ctx(), front);
            return;
        }
        egui::Panel::top("menu-bar")
            .frame(theme::bar(own_window).inner_margin(Margin::symmetric(4, 1)))
            .show_separator_line(true)
            .show(ui, |ui| {
                if asks {
                    ui.disable();
                } else {
                    self.menu_keys(ui, front);
                }
                // In two lines where the window is very narrow.
                MenuBar::new().ui(ui, |ui| ui.horizontal_wrapped(|ui| self.menus(ui, front)));
            });
        self.search_ui(ui.ctx(), front);
    }

    /// Alt alone shows the menu bar and hides it, as usual on Windows.
    fn follow_alt(&mut self, ctx: &egui::Context) {
        let window = ctx.viewport_id();
        let (alt, other) = ctx.input(|i| {
            let more = i.modifiers.ctrl || i.modifiers.shift || i.modifiers.command;
            let pressed = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseWheel { .. }
                        | egui::Event::WindowFocused(false)
                )
            });
            (i.modifiers.alt, more || pressed || !i.focused)
        });
        self.alt = match self.alt.filter(|a| a.0 == window) {
            None if alt => Some((window, !other)),
            Some((_, alone)) if alt => Some((window, alone && !other)),
            Some((_, alone)) => {
                if alone && !other {
                    self.toggle_menu_bar(window);
                    ctx.request_repaint();
                }
                None
            }
            // Perhaps it is that of another window.
            None => self.alt,
        };
    }

    #[cfg(test)]
    pub fn has_menu_bar(&self) -> bool {
        self.settings.program.menu_bar || self.menu_window == Some(ViewportId::ROOT)
    }

    pub(super) fn toggle_menu_bar(&mut self, window: ViewportId) {
        self.menu_window = (self.menu_window != Some(window)).then_some(window);
    }

    pub(super) fn search_from(&mut self, id: ViewId) {
        let front = Front {
            tab: Some(Tab::View(id)),
            view: Some(id),
            own_window: self.windows.torn_off.contains(&Tab::View(id)),
        };
        self.begin_search(self.window_of(Tab::View(id)), front);
    }

    /// Opens the command search.
    fn begin_search(&mut self, window: ViewportId, front: Front) {
        let mut all = search::functions(|ui| self.menus(ui, front));
        // Entries without a usual key can have got one.
        for (id, menus, name) in keys::FUNCTIONS {
            let same =
                |f: &&mut search::Function| f.name == name && f.menus.iter().eq(menus.iter());
            if let Some(function) = all.iter_mut().find(same) {
                function.keys = keys::of(id);
            }
        }
        self.search = Some((window, Search::new(all)));
    }

    /// All entries of the menus for the study that is open.
    #[cfg(test)]
    pub fn functions(&mut self) -> Vec<search::Function> {
        let view = self.views.values().next().map(|v| v.id);
        let front = Front {
            tab: view.map(Tab::View),
            view,
            own_window: false,
        };
        search::functions(|ui| self.menus(ui, front))
    }

    fn search_ui(&mut self, ctx: &egui::Context, front: Front) {
        let Some((window, search)) = &mut self.search else {
            return;
        };
        if *window != ctx.viewport_id() {
            return;
        }
        match search.ui(ctx) {
            Answer::Open => {}
            Answer::Closed => self.search = None,
            Answer::Chosen(function) => {
                self.search = None;
                search::press(ctx, &function, |ui| self.menus(ui, front));
            }
        }
    }

    fn menus(&mut self, ui: &mut Ui, front: Front) {
        keys::drawing(scope(front.tab), || self.all_menus(ui, front));
    }

    fn all_menus(&mut self, ui: &mut Ui, front: Front) {
        // All of them have room in the smallest window.
        if ui.available_width() < 560.0 {
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some(font) = ui.style_mut().text_styles.get_mut(&egui::TextStyle::Button) {
                font.size -= 0.5;
            }
        }
        search::sub(ui, "File", |ui| self.file_menu(ui, front));
        search::sub(ui, "Network", |ui| self.network_menu(ui, front));
        search::sub(ui, "Edit", |ui| self.edit_menu(ui, front));
        search::sub(ui, "Format", |ui| self.format_menu(ui, front));
        let view = front.view.is_some();
        ui.add_enabled_ui(view, |ui| {
            search::sub(ui, "2D Viewer", |ui| {
                self.in_view(front, |view, cx| view.image_menu(ui, cx));
            });
        });
        let series = self.series_for_volume(front);
        ui.add_enabled_ui(series.is_some(), |ui| {
            search::sub(ui, "3D Viewer", |ui| self.volume_menu(ui, front, series));
        });
        ui.add_enabled_ui(view, |ui| {
            search::sub(ui, "ROI", |ui| {
                self.in_view(front, |view, cx| view.roi_menu(ui, cx));
            });
        });
        search::sub(ui, "Plugins", |ui| {
            let study = match self.about(front)[..] {
                [study] => Some(study),
                _ => None,
            };
            let offers = self.features.plugins.offers();
            self.with_features(|_, cx| {
                plugins::entries(ui, cx.services, &offers, study, front.view);
            });
        });
        search::sub(ui, "Recent Studies", |ui| {
            self.in_browser(|browser, cx| browser.recent_menu(ui, cx));
        });
        search::sub(ui, "Window", |ui| self.window_menu(ui, front));
    }

    fn menu_keys(&mut self, ui: &Ui, front: Front) {
        let query = keys::action("query").map(|a| (a, keys::is_usual("query")));
        // In Horos the usual key resets the image there, and with another key it is for the
        // query.
        let not_now = query
            .filter(|q| q.1 && front.view.is_some())
            .map(|q| q.0.id);
        let wanted = |a: &keys::Action| Some(a.id) != not_now;
        for action in keys::take_everywhere(ui, scope(front.tab), wanted) {
            if action.id == "search" {
                // First the field for patients, where it stands. From there all functions.
                if !(front.is_list() && self.browser.go_to_search(ui.ctx())) {
                    self.begin_search(ui.ctx().viewport_id(), front);
                }
            } else if let Some((act, _)) = Act::KEYS.iter().find(|k| k.1 == action.id) {
                if self.can(*act, front) {
                    self.act(*act, front, ui.ctx());
                }
            } else {
                self.press_entry(action.id, front, ui.ctx());
            }
        }
    }

    /// An entry of the menus that has no name of its own here.
    fn press_entry(&mut self, id: &str, front: Front, ctx: &egui::Context) {
        let Some((_, menus, name)) = keys::FUNCTIONS.iter().find(|f| f.0 == id) else {
            return;
        };
        let all = search::functions(|ui| self.menus(ui, front));
        let found = all
            .iter()
            .find(|f| f.name == *name && f.menus.iter().eq(menus.iter()));
        if let Some(function) = found.filter(|f| f.enabled) {
            search::press(ctx, function, |ui| self.menus(ui, front));
        }
    }

    fn entry(&mut self, ui: &mut Ui, text: &str, act: Act, front: Front) {
        let button = match Act::KEYS.iter().find(|k| k.0 == act) {
            Some((_, id)) => keyed(text, id),
            None => Button::new(text),
        };
        if ui.add_enabled(self.can(act, front), button).clicked() {
            self.act(act, front, ui.ctx());
        }
    }

    /// The studies that a command is about: that of the view, or those selected in the list.
    fn about(&self, front: Front) -> Vec<StudyId> {
        match front.view.and_then(|id| self.views.get(&id.0)) {
            Some(view) => vec![view.study],
            None if front.is_list() => self.browser.selected(),
            None => Vec::new(),
        }
    }

    fn can(&self, act: Act, front: Front) -> bool {
        let open = self.library_open();
        let studies = || self.about(front).len();
        match act {
            Act::ShowDatabase | Act::Query => open,
            Act::Import => open && self.importing.is_none(),
            Act::Settings => open && self.closing.is_none(),
            Act::Print | Act::Mail if front.pictures().is_some() => open,
            Act::Send
            | Act::Route
            | Act::ShareWeb
            | Act::Mail
            | Act::Export
            | Act::Raw
            | Act::Burn
            | Act::Anonymize => open && studies() > 0,
            Act::Capture | Act::CaptureKey | Act::Copy | Act::CopyNamed => match front.view {
                Some(id) => self.views.get(&id.0).is_some_and(|v| v.active().is_some()),
                None => false,
            },
            Act::CaptureMarked => open && studies() == 1,
            Act::ShowFile => match front.view.and_then(|id| self.views.get(&id.0)) {
                Some(view) => view.front().is_some(),
                None => open && studies() == 1,
            },
            Act::QueryPatient => open && studies() == 1,
            Act::Print | Act::Report | Act::Documents | Act::Jpeg | Act::Png | Act::Tiff => {
                open && studies() == 1
            }
            Act::MetaData => match front.view.and_then(|id| self.views.get(&id.0)) {
                Some(view) => view.meta_data().is_some(),
                None => open && studies() == 1,
            },
            Act::Movie => open && studies() == 1 && self.series_for_movie(front).is_some(),
            Act::Delete => open && front.is_list() && studies() > 0,
            Act::CloseWindow => front.tab.is_some() && !front.is_list(),
            Act::Minimize => true,
            Act::CloseAll => !self.views.is_empty(),
            Act::SaveWorkspace => self.study_for_workspace(front.view).is_some(),
            Act::LoadWorkspace => open,
        }
    }

    fn ask(&self, request: feature::Request) {
        self.tasks.bus.send(Message::Request(request));
    }

    fn act(&mut self, act: Act, front: Front, ctx: &egui::Context) {
        let studies = self.about(front);
        let to = feature::Request::To;
        match act {
            Act::ShowDatabase => {
                self.show_studies();
                if front.own_window {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                }
            }
            Act::Import => self.browser_request(Request::PickFiles),
            Act::Settings => self.show_settings(front.own_window),
            Act::Send if front.is_list() => {
                let command = self.browser.sending();
                self.ask(to(Kind::Pacs, command));
            }
            Act::Send => self.ask(to(Kind::Pacs, Command::SendStudies(studies))),
            Act::Route => self.ask(to(Kind::Pacs, Command::ApplyRule(studies))),
            Act::ShareWeb => self.ask(to(Kind::Web, Command::ShareStudies(studies))),
            Act::Mail | Act::Print if front.pictures().is_some() => {
                let to = match act {
                    Act::Mail => made::To::Mail,
                    _ => made::To::Paper,
                };
                if let Some(FeatureTab(kind, tab)) = front.pictures() {
                    self.ask(feature::Request::To(kind, Command::HandOn(tab, to)));
                }
            }
            Act::Mail => {
                let view = front.view.and_then(|id| self.view_mut(id));
                let shown = view.and_then(|v| v.images(movie::Format::Jpeg));
                self.ask(mail::ask(studies, shown));
            }
            Act::Export if front.is_list() => {
                self.in_browser(|browser, cx| browser.export(cx));
            }
            Act::Export => self.ask(to(Kind::Media, Command::Export(studies))),
            Act::Raw => match front.is_list().then(|| self.browser.chosen_series()) {
                Some(series) if !series.is_empty() => {
                    self.ask(to(Kind::Media, Command::ExportSeriesRaw(series)));
                }
                _ => self.ask(to(Kind::Media, Command::ExportRaw(studies))),
            },
            Act::Jpeg => self.export_images(front, movie::Format::Jpeg),
            Act::Png => self.export_images(front, movie::Format::Png),
            Act::Tiff => self.export_images(front, movie::Format::Tiff),
            Act::Capture | Act::CaptureKey => {
                let mark = act == Act::CaptureKey;
                let view = front.view.and_then(|id| self.view_mut(id));
                if let Some(command) = view.and_then(|v| v.capture(mark)) {
                    self.ask(to(Kind::Movie, command));
                }
            }
            Act::CaptureMarked => {
                if let [study] = studies[..] {
                    let view = front.view.and_then(|id| self.view_mut(id));
                    let shown = view.and_then(StudyView::shown_as);
                    self.ask(movie::ask_marked(study, shown));
                }
            }
            Act::Copy | Act::CopyNamed => {
                if let Some(id) = front.view {
                    self.copy_image(id, act == Act::CopyNamed);
                }
            }
            Act::ShowFile => {
                let image = front.view.and_then(|id| self.views.get(&id.0)?.front());
                self.show_file(ctx.viewport_id(), image.map(|i| i.1), &studies);
            }
            Act::Movie if front.view.is_some() => {
                self.in_view(front, |view, cx| view.ask_movie(cx));
            }
            Act::Movie => {
                if let Some(row) = self.browser.shown_series() {
                    self.ask(movie::ask(row.study, row.id));
                }
            }
            Act::MetaData if front.view.is_some() => {
                self.in_view(front, |view, cx| view.ask_meta_data(cx));
            }
            Act::MetaData => {
                if let [study] = studies[..] {
                    let shown = self.browser.shown_series();
                    let shown = shown.filter(|s| s.study == study).map(|s| s.id);
                    self.ask(metadata::ask(study, shown));
                }
            }
            Act::Documents => {
                if let [study] = studies[..] {
                    self.ask(documents::ask(study, None));
                }
            }
            Act::Burn => self.ask(to(Kind::Media, Command::Burn(studies))),
            Act::Anonymize => self.ask(to(Kind::Pacs, Command::Anonymize(studies))),
            Act::Delete => self.browser.delete_selection(),
            Act::Print if front.view.is_some() => self.in_view(front, |view, cx| view.print(cx)),
            Act::Print => {
                if let [study] = studies[..] {
                    let shown = None;
                    self.ask(to(Kind::Print, Command::Print { study, shown }));
                }
            }
            Act::Report => {
                if let [study] = studies[..] {
                    self.ask(to(Kind::Report, Command::Reports(study)));
                }
            }
            Act::Query => self.show_network(pacs::QUERY),
            Act::QueryPatient => {
                if let [study] = studies[..]
                    && let Some(library) = self.library()
                    && let Ok(Some(row)) = library.study(study)
                {
                    let patient = viewer_pacs::PatientKey {
                        name: row.patient_name,
                        id: row.patient_id,
                        birth_date: row.patient_birth_date,
                    };
                    self.ask(to(Kind::Pacs, Command::QueryPatient(patient)));
                }
            }
            Act::CloseWindow => match front.tab {
                Some(Tab::View(id)) => self.view_request(id, ViewRequest::Close),
                Some(Tab::Feature(tab)) => self.close_feature_tab(tab),
                _ => {}
            },
            Act::SaveWorkspace => self.save_workspace_from(front.view),
            Act::LoadWorkspace => self.show_arrange(arrange::WORKSPACES),
            Act::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
            Act::CloseAll => {
                let views: Vec<ViewId> = self.views.values().map(|v| v.id).collect();
                for view in views {
                    self.view_request(view, ViewRequest::Close);
                }
            }
        }
    }

    fn export_images(&mut self, front: Front, format: movie::Format) {
        let of_view = front.view.and_then(|id| self.view_mut(id)?.images(format));
        if let Some(command) = of_view {
            self.ask(feature::Request::To(Kind::Movie, command));
        } else if let [study] = self.about(front)[..] {
            let series = match front.is_list() {
                true => self.browser.chosen_series(),
                false => Vec::new(),
            };
            let series = match series[..] {
                [one] => Some(one),
                _ => None,
            };
            self.ask(movie::ask_images(study, series, format));
        }
    }

    pub fn copy_image(&mut self, view: ViewId, named: bool) {
        (self.notice, self.trouble) = (None, None);
        let command = self.view_mut(view).and_then(|v| v.copy(named));
        match command {
            Some(command) => self.ask(feature::Request::To(Kind::Movie, command)),
            None => self.trouble = Some("There is no image to copy.".into()),
        }
    }

    /// The file of this image, or else that of the first one of the study.
    pub fn show_file(&mut self, window: ViewportId, image: Option<ImageId>, studies: &[StudyId]) {
        let Shelf::Open(library) = &self.shelf else {
            return;
        };
        let file = match (image, studies) {
            (Some(image), _) => library.image_file(image).map(Some),
            (None, [study]) => library.study_files(*study).map(|files| {
                let mut files = files.into_iter();
                files.find(|f| f.has_pixels)
            }),
            _ => return,
        };
        match file {
            Ok(Some(file)) => self.handout.ask(window, file.path),
            Ok(None) => self.trouble = Some("This study has no image.".into()),
            Err(e) => self.trouble = Some(format!("The file was not found: {e}")),
        }
    }

    fn show_arrange(&self, tab: u32) {
        self.ask(feature::Request::Show(FeatureTab(Kind::Arrange, tab)));
    }

    fn show_network(&self, tab: u32) {
        self.ask(feature::Request::Show(FeatureTab(Kind::Pacs, tab)));
    }

    /// Does something with the view as while it is drawn.
    fn in_view(&mut self, front: Front, work: impl FnOnce(&mut StudyView, &mut ViewContext)) {
        let Some(id) = front.view else {
            return;
        };
        for request in self.with_drawn_view(id, front.own_window, false, work) {
            self.view_request(id, request);
        }
    }

    fn in_browser(&mut self, work: impl FnOnce(&mut Browser, &mut BrowserContext)) {
        for request in self.with_browser(false, work) {
            self.browser_request(request);
        }
    }

    // Menus

    fn file_menu(&mut self, ui: &mut Ui, front: Front) {
        ui.set_min_width(260.0);
        self.entry(ui, "Show Database Window", Act::ShowDatabase, front);
        let list = &mut self.settings.browser;
        let sources = ui.checkbox(&mut list.albums, "Albums & Sources Drawer");
        let history = ui.checkbox(&mut list.panes.show_history, "History Drawer");
        if sources.changed() || history.changed() {
            self.save_settings();
        }
        ui.separator();
        self.in_browser(|browser, _| browser.album_menu_of_bar(ui));
        ui.separator();
        search::sub(ui, "Report", |ui| {
            self.entry(ui, "Open Report…", Act::Report, front);
        });
        search::sub(ui, "Import", |ui| {
            self.entry(ui, "Import Files…", Act::Import, front);
            let folder = Button::new("Import Folder…");
            if ui
                .add_enabled(self.can(Act::Import, front), folder)
                .clicked()
            {
                self.browser_request(Request::PickFolder);
            }
            self.in_browser(|browser, _| browser.more_imports(ui));
        });
        search::sub(ui, "Export", |ui| {
            self.entry(ui, "Export to DICOM Network Node…", Act::Send, front);
            self.entry(ui, "Export to Movie…", Act::Movie, front);
            self.entry(ui, "Export to JPEG…", Act::Jpeg, front);
            self.entry(ui, "Export to PNG…", Act::Png, front);
            self.entry(ui, "Export to TIFF…", Act::Tiff, front);
            self.entry(ui, "Export to Raw Data…", Act::Raw, front);
            self.entry(ui, "Export to DICOM File(s)…", Act::Export, front);
            ui.separator();
            self.entry(ui, "Save Image with ROIs as DICOM…", Act::Capture, front);
            let text = "Save as DICOM SC and Mark as Key Image…";
            self.entry(ui, text, Act::CaptureKey, front);
            let text = "Export ROI and Key Images as a DICOM Series…";
            self.entry(ui, text, Act::CaptureMarked, front);
        });
        self.entry(ui, "Show in the Folder…", Act::ShowFile, front);
        self.entry(ui, "Send by E-mail…", Act::Mail, front);
        ui.separator();
        self.entry(ui, "Burn…", Act::Burn, front);
        self.entry(ui, "Anonymize…", Act::Anonymize, front);
        let search = keyed("Search", "list.search");
        if ui.add_enabled(front.is_list(), search).clicked() {
            self.browser.begin_search();
        }
        self.entry(ui, "Delete Selected Exam…", Act::Delete, front);
        self.entry(ui, "Meta-Data…", Act::MetaData, front);
        self.entry(ui, documents::NAME, Act::Documents, front);
        let some = front.is_list() && !self.browser.selected().is_empty();
        ui.add_enabled_ui(some, |ui| {
            search::sub(ui, "Selected Exam", |ui| {
                self.in_browser(|browser, cx| browser.actions(ui, cx));
            });
        });
        ui.separator();
        self.in_browser(|browser, cx| browser.library_entries(ui, cx));
        ui.separator();
        self.entry(ui, "Close Window", Act::CloseWindow, front);
        self.entry(ui, "Print…", Act::Print, front);
        ui.separator();
        if ui.button("Quit").clicked() {
            let ctx = ui.ctx();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        }
    }

    fn network_menu(&mut self, ui: &mut Ui, front: Front) {
        ui.set_min_width(240.0);
        self.entry(ui, "Export to DICOM Network Node…", Act::Send, front);
        self.entry(ui, "Apply Routing Rule…", Act::Route, front);
        self.entry(ui, "Share with a Web Account…", Act::ShareWeb, front);
        ui.separator();
        self.entry(ui, "Query / Retrieve Window…", Act::Query, front);
        self.entry(ui, feature::QUERY_PATIENT, Act::QueryPatient, front);
        if ui.button("DICOM Auto Query/Retrieve…").clicked() {
            self.show_network(pacs::AUTO);
        }
        if ui.button("PACS On-Demand…").clicked() {
            self.show_network(pacs::SETTINGS);
        }
        ui.separator();
        if ui.button("Shared Libraries…").clicked() {
            self.show_network(pacs::SHARED);
        }
        if ui.button("Web Server…").clicked() {
            let tab = FeatureTab(Kind::Web, web::TAB);
            self.ask(feature::Request::Show(tab));
        }
        if ui.button("Links and Other Programs…").clicked() {
            let tab = FeatureTab(Kind::Control, crate::control::TAB);
            self.ask(feature::Request::Show(tab));
        }
        ui.separator();
        if ui.button("Network Logs").clicked() {
            self.show_network(pacs::TRANSFERS);
        }
        if ui.button("Nodes and Listener…").clicked() {
            self.show_network(pacs::SETTINGS);
        }
    }

    fn edit_menu(&mut self, ui: &mut Ui, front: Front) {
        if front.view.is_some() {
            self.in_view(front, |view, _| view.undo_entries(ui));
        } else {
            for text in ["Undo", "Redo"] {
                ui.add_enabled(false, Button::new(text));
            }
        }
        ui.separator();
        let copy = keyed("Copy Image", "copy");
        // The system has this key, so it is not among those that can be changed.
        let keys = match cfg!(target_os = "macos") {
            true => "Cmd+C",
            false => "Ctrl+C",
        };
        let copy = copy.shortcut_text(search::key(keys));
        let copy = ui.add_enabled(self.can(Act::Copy, front), copy);
        let hint = "As it is on the screen, without the name of the patient";
        if copy.on_hover_text(hint).clicked() {
            self.act(Act::Copy, front, ui.ctx());
        }
        let text = "Copy Image with the Patient's Name";
        self.entry(ui, text, Act::CopyNamed, front);
        ui.separator();
        let all = keyed("Select All", "list.all");
        if ui.add_enabled(front.is_list(), all).clicked() {
            self.browser.select_all();
        }
    }

    fn format_menu(&mut self, ui: &mut Ui, front: Front) {
        let bar = match front.tab {
            Some(Tab::Studies) => Some(TOOLBAR),
            Some(Tab::View(_)) => Some("dock"),
            _ => None,
        };
        let customize = Button::new("Customize Toolbar…");
        if ui.add_enabled(bar.is_some(), customize).clicked()
            && let Some(bar) = bar
        {
            toolbar::open_sheet(ui.ctx(), bar);
        }
        let covers = self.full_screen.is_some();
        let full = Button::selectable(covers, "Fullscreen")
            .shortcut_text(search::own_key(&keys::of("fullscreen")));
        if ui.add_enabled(front.view.is_some(), full).clicked()
            && let Some(id) = front.view
        {
            self.view_request(id, ViewRequest::FullScreen(!covers));
        }
    }

    /// The series in the active tile, or the one that is shown in large below the list.
    fn series_for_volume(&self, front: Front) -> Option<SeriesId> {
        let row = match front.view {
            Some(id) => &self.views.get(&id.0)?.active()?.row,
            None if front.is_list() => self.browser.shown_series()?,
            None => return None,
        };
        (row.frame_count > 1).then_some(row.id)
    }

    /// For a film, which a series of marked images can be as well.
    fn series_for_movie(&self, front: Front) -> Option<SeriesId> {
        match front.view {
            Some(id) => {
                let content = self.views.get(&id.0)?.active()?;
                (content.viewport.frame_count() > 1).then_some(content.row.id)
            }
            None => self.series_for_volume(front),
        }
    }

    fn volume_menu(&mut self, ui: &mut Ui, front: Front, series: Option<SeriesId>) {
        ui.set_min_width(180.0);
        let Some(series) = series else {
            for text in VOLUME {
                ui.add_enabled(false, Button::new(text));
            }
            return;
        };
        let content = front.view.and_then(|id| self.views.get(&id.0)?.active());
        let planes = match content {
            Some(content) => content.planes(None),
            None => Planes::of(series),
        };
        let whole = planes.clone().whole();
        let entries = [
            (VOLUME[0], Kind::Mpr, Command::OpenPlanes(whole.clone())),
            (VOLUME[1], Kind::Cpr, Command::OpenSeries(series)),
            (VOLUME[2], Kind::Mpr, Command::OpenPlanes(planes)),
            (
                VOLUME[3],
                Kind::Volume3d,
                Command::OpenVolume(whole.clone(), false),
            ),
            (VOLUME[4], Kind::Volume3d, Command::OpenVolume(whole, true)),
            (VOLUME[5], Kind::Volume3d, Command::OpenEndoscopy(series)),
        ];
        for (text, kind, command) in entries {
            if ui.button(text).clicked() {
                self.ask(feature::Request::To(kind, command));
            }
        }
    }

    fn window_menu(&mut self, ui: &mut Ui, front: Front) {
        ui.set_min_width(220.0);
        self.entry(ui, "Minimize", Act::Minimize, front);
        if let Some(tab) = front.tab.filter(|_| !front.is_list()) {
            let text = if front.own_window {
                "Into the Main Window"
            } else {
                "Into an Own Window"
            };
            if ui.button(text).clicked() {
                if front.own_window {
                    self.dock_tab(tab);
                } else {
                    self.tear_off_tab(tab);
                }
            }
        }
        self.entry(ui, "Close All Viewers", Act::CloseAll, front);
        ui.separator();
        self.entry(ui, "Save Workspace State…", Act::SaveWorkspace, front);
        self.entry(ui, "Load Workspace State…", Act::LoadWorkspace, front);
        if ui.button("Hanging Protocols…").clicked() {
            self.show_arrange(arrange::PROTOCOLS);
        }
        if ui.button("Keyboard Shortcuts…").clicked() {
            self.show_arrange(arrange::KEYS);
        }
        ui.separator();
        let always = &mut self.settings.program.menu_bar;
        if ui.checkbox(always, "Always Show the Menu Bar").changed() {
            self.save_settings();
        }
        let all = Button::new("Bring All to Front");
        if ui.add_enabled(!self.views.is_empty(), all).clicked() {
            self.show_viewers();
        }
        ui.separator();
        let docked = self.windows.dock.iter_all_tabs().map(|t| *t.1);
        let tabs: Vec<Tab> = docked.chain(self.windows.torn_off.clone()).collect();
        for tab in tabs {
            let title = match tab {
                Tab::Studies => "Local Database".to_owned(),
                Tab::View(id) => match self.views.get(&id.0) {
                    Some(view) => view.title(),
                    None => continue,
                },
                Tab::Feature(tab) => self.features.get(tab.0).title(tab.1),
            };
            if ui.radio(front.tab == Some(tab), title).clicked() {
                self.show(tab);
            }
        }
    }
}
