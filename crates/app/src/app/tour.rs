//! The interactive tour in the windows: what they show, what a step needs, and what the program
//! for the tour must not do.

use super::{App, Shelf, Tab};
use crate::arrange;
use crate::feature::{Command, FeatureTab, Kind, Planes, Request};
use crate::guide::{self, At, Facts, Guide, Wish, practice};
use crate::tasks::Message;
use crate::viewer::{StudyView, ViewId};
use eframe::egui::{Context, Key, Popup, Ui, ViewportCommand, ViewportId};
use std::path::PathBuf;
use viewer_library::StudyId;
use viewer_mpr::View;

const NOT_HERE: &str = "This does nothing in the practice window. Use the main program for it.";
const ONLY_PRACTICE: &str =
    "Only practice images can be opened here. Open your own studies in the main program.";

impl App {
    /// Before the library is opened.
    pub fn set_guide(&mut self, guide: Guide) {
        if let Some(studies) = guide.studies() {
            practice::choose_from(studies);
            self.folder_dialog = practice::chosen;
            self.files_dialog = practice::chosen;
        }
        self.guide = guide;
        self.prepare_study(guide::Study::Now);
    }

    /// Imports a practice study without a word, unless it is in the library.
    fn prepare_study(&mut self, study: guide::Study) {
        let Some(below) = self.guide.studies() else {
            return;
        };
        let then = |paths| Message::Request(Request::Import(paths));
        match practice::make(study, below, &self.tasks, then) {
            Ok(()) => self.guide.quiet += 1,
            Err(e) => self.trouble = Some(e),
        }
    }

    /// Those that this program may open. In the user's own program these are all.
    pub(super) fn may_open(&mut self, mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
        if let Some(studies) = self.guide.studies() {
            let count = paths.len();
            paths.retain(|p| p.starts_with(studies));
            if paths.len() < count {
                self.notice = Some(ONLY_PRACTICE.into());
            }
        }
        paths
    }

    /// Whether the program for the tour does not do this: what reaches other computers, other
    /// programs and other libraries.
    pub(super) fn refuses(&mut self, request: &Request) -> bool {
        let kind = match request {
            Request::To(kind, _) | Request::Show(FeatureTab(kind, _)) => *kind,
            _ => return false,
        };
        let away = matches!(
            kind,
            Kind::Pacs | Kind::Web | Kind::Control | Kind::Migrate | Kind::Mail | Kind::Plugins
        );
        self.guide.is_practice() && away && self.refuse()
    }

    /// The same for the window with the databases.
    pub(super) fn keeps_library(&mut self) -> bool {
        self.guide.is_practice() && self.refuse()
    }

    fn refuse(&mut self) -> bool {
        self.notice = Some(NOT_HERE.into());
        true
    }

    /// The tour, from a menu. In its own program the chapter begins here.
    pub(super) fn begin_tour(&mut self, chapter: Option<&'static str>) {
        if self.guide.is_practice() {
            self.guide.show(chapter.and_then(guide::chapters::chapter));
        } else if let Err(e) = (self.start_tour)(chapter, &self.folder) {
            self.trouble = Some(e);
        } else {
            self.notice = Some("The tour opens in a window of its own.".into());
        }
    }

    pub(super) fn help_menu(&mut self, ui: &mut Ui) {
        if ui.button(guide::MENU).clicked() {
            self.begin_tour(None);
        }
        ui.separator();
        for chapter in guide::CHAPTERS {
            if ui.button(format!("Tour: {}", chapter.name)).clicked() {
                self.begin_tour(Some(chapter.id));
            }
        }
    }

    /// The study with this UID, when it is in the library.
    fn practice_study(&self, study: guide::Study) -> Option<StudyId> {
        let Shelf::Open(library) = &self.shelf else {
            return None;
        };
        let found = library.studies_by_study_instance_uid(&study.uid()).ok()?;
        found.first().map(|r| r.id)
    }

    /// The tab that a step looks at: the one that the user works in.
    fn tab_for_guide(&mut self) -> Option<Tab> {
        let ctx = self.tasks.bus.ctx();
        let torn = self.windows.torn_off.iter().copied();
        let mut torn =
            torn.filter(|t| ctx.input_for(t.viewport(), |i| i.viewport().focused) == Some(true));
        torn.next().or_else(|| self.windows.focused())
    }

    pub fn facts(&mut self) -> Facts {
        let tab = self.tab_for_guide();
        let window = tab.map_or(ViewportId::ROOT, |t| self.window_of(t));
        let ctx = self.tasks.bus.ctx();
        let mut all = vec![ViewportId::ROOT, window];
        all.dedup();
        let works = all
            .into_iter()
            .any(|w| ctx.input_for(w, |i| i.pointer.any_down()));
        let mut horos = self.settings.keys.clone();
        horos.as_in_horos();
        let mut facts = Facts {
            window: Some(window),
            works,
            ready: true,
            reports: self.guide.reports,
            report: self.report.is_some(),
            search: self.browser.searched().to_owned(),
            table: self.settings.browser.view == crate::browser::View::Table,
            menu_bar: self.settings.program.menu_bar || self.menu_window.is_some(),
            searches: self.search.is_some(),
            keys_of_horos: horos == self.settings.keys,
            ..Facts::default()
        };
        match tab {
            Some(Tab::Studies) => {
                facts.front = if facts.table { At::List } else { At::Patients };
                facts.ready = self.browser.total().is_some_and(|n| n > 0);
            }
            Some(Tab::View(id)) => self.view_facts(id, &mut facts),
            Some(Tab::Feature(FeatureTab(Kind::Mpr, tab))) => {
                facts.front = At::Mpr;
                let scene = self.features.mpr.window(tab).and_then(|w| w.scene());
                facts.planes = scene.map(|s| {
                    let planes = s.planes.get();
                    let slabs = View::ALL.map(|v| planes.slab(v).0);
                    guide::Planes {
                        cross: planes.crosshair(),
                        normals: View::ALL.map(|v| planes.normal(v)),
                        slab: slabs.into_iter().fold(0.0, f64::max),
                    }
                });
                facts.ready = facts.planes.is_some();
            }
            Some(Tab::Feature(FeatureTab(Kind::Volume3d, tab))) => {
                facts.front = At::Volume;
                let needs_gpu = self.gfx.is_some();
                let window = self.features.volume3d.window(tab);
                facts.ready = window.is_some_and(|w| w.answered(needs_gpu));
                facts.volume = window.and_then(|w| w.scene()).map(|s| guide::Volume {
                    direction: s.camera().direction,
                    mode: s.mode,
                    preset: s.curve.name.clone(),
                });
            }
            Some(Tab::Feature(FeatureTab(Kind::Arrange, arrange::KEYS))) => facts.front = At::Keys,
            Some(Tab::Feature(FeatureTab(Kind::Movie, tab))) => {
                facts.exports = self.features.movie.is_for_files(tab);
            }
            Some(Tab::Feature(FeatureTab(Kind::Print, _))) => facts.prints = true,
            Some(Tab::Feature(_)) | None => {}
        }
        facts
    }

    fn view_facts(&self, id: ViewId, facts: &mut Facts) {
        let pair = self.pair_of(id).filter(|p| {
            let [a, b] = p.views.map(Tab::View);
            self.windows.are_beside(a, b)
        });
        // The first of two stays the first, whichever is worked in.
        let id = pair.map_or(id, |p| p.views[0]);
        let other = pair.and_then(|p| self.view(p.views[1]));
        facts.front = if pair.is_some() { At::Pair } else { At::Viewer };
        let view = self.view(id);
        facts.view = view.and_then(StudyView::for_guide);
        let seen = |v: &StudyView| v.has_images() && v.for_guide().is_some();
        facts.ready = view.is_some_and(seen) && other.is_none_or(seen);
        if let Some(other) = other.and_then(StudyView::for_guide) {
            facts.other = Some(other.image);
            if let Some(view) = &mut facts.view {
                view.on.extend(other.on);
                view.shapes.extend(other.shapes);
                view.tool = view.tool.or(other.tool);
            }
        }
    }

    /// Before the windows are drawn.
    pub(super) fn guide_logic(&mut self, ctx: &Context) {
        let list = self.windows.fronts() == [Tab::Studies] && self.report.is_none();
        let free = list
            && self.library_open()
            && self.closing.is_none()
            && self.importing.is_none()
            && !self.has_waiting_files()
            && !self.databases.is_shown()
            && !self.preferences.is_shown();
        self.guide.offer(free);
        let facts = if self.guide.is_at_a_step() {
            self.facts()
        } else {
            Facts::default()
        };
        self.guide_window = facts.window.unwrap_or(ViewportId::ROOT);
        for wish in self.guide.logic(&facts, ctx) {
            self.guide_wish(wish);
        }
        if let Some(at) = self.guide_goes
            && self.library_open()
            && self.bring(at)
        {
            self.guide_goes = None;
        }
        // Whoever uses Esc during this frame needs it more than the tour.
        self.guide_escape = self.guide.is_at_a_step() && !self.escape_is_needed(ctx);
    }

    fn guide_wish(&mut self, wish: Wish) {
        match wish {
            Wish::Begin(chapter) => self.begin_tour(chapter),
            Wish::Go(at) => self.guide_goes = Some(at),
            // The card has this button in the window of the tour only.
            Wish::Close if !self.guide.is_practice() => {}
            Wish::Close => {
                let ctx = self.tasks.bus.ctx();
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            }
        }
        self.tasks.bus.ctx().request_repaint();
    }

    /// Shows what a step is about. Says whether that is done, or has to wait for an import.
    fn bring(&mut self, at: At) -> bool {
        // The page may show the older study, which has nothing to be compared with.
        let is_there = at != At::Patients && self.facts().is_at(at);
        if !self.guide.is_practice() || is_there {
            return true;
        }
        if self.full_screen.is_some() {
            self.set_full_screen(None);
        }
        // It would lie over what comes.
        self.search = None;
        let Some(study) = self.practice_study(guide::Study::Now) else {
            return false;
        };
        match at {
            At::Anywhere => {}
            At::List => self.list_in_front(),
            At::Patients => {
                if self.practice_study(guide::Study::Before).is_none() {
                    if self.guide.quiet == 0 {
                        self.prepare_study(guide::Study::Before);
                    }
                    return false;
                }
                let patients = crate::browser::View::Patients;
                self.settings.browser.view = patients;
                self.browser.show_view(patients);
                self.browser.clear_filters();
                // The list has one patient, with the newest study.
                self.browser.select(0, study);
                self.list_in_front();
            }
            At::Viewer => {
                let open = self.last_view.filter(|v| self.views.contains_key(&v.0));
                match open {
                    Some(view) => self.show(Tab::View(view)),
                    None => drop(self.open(study, None)),
                }
            }
            At::Pair => {
                let Some(before) = self.practice_study(guide::Study::Before) else {
                    if self.guide.quiet == 0 {
                        self.prepare_study(guide::Study::Before);
                    }
                    return false;
                };
                if let Some(view) = self.open(study, None) {
                    self.open_beside(view, before);
                }
            }
            At::Mpr | At::Volume => return self.bring_volume(at, study),
            At::Keys => {
                let keys = FeatureTab(Kind::Arrange, arrange::KEYS);
                self.request(Request::Show(keys));
            }
        }
        true
    }

    fn bring_volume(&mut self, at: At, study: StudyId) -> bool {
        let (kind, last) = match at {
            At::Mpr => (Kind::Mpr, self.features.mpr.last()),
            _ => (Kind::Volume3d, self.features.volume3d.last()),
        };
        let open = match kind {
            Kind::Mpr => self.features.mpr.window(last).is_some(),
            _ => self.features.volume3d.window(last).is_some(),
        };
        if open {
            self.request(Request::Show(FeatureTab(kind, last)));
            return true;
        }
        let Shelf::Open(library) = &self.shelf else {
            return false;
        };
        let series = library.series(study).unwrap_or_default();
        let Some(series) = series.iter().max_by_key(|s| s.frame_count) else {
            return false;
        };
        let planes = Planes::of(series.id);
        let command = match kind {
            Kind::Mpr => Command::OpenPlanes(planes),
            _ => Command::OpenVolume(planes, true),
        };
        self.request(Request::To(kind, command));
        true
    }

    /// The card, in the window with what the step is about.
    pub(super) fn guide_card(&mut self, ui: &mut Ui, window: ViewportId) {
        if self.guide_window != window || self.closing.is_some() {
            return;
        }
        let mouse = self.settings.viewer.mouse;
        let buttons = guide::Buttons {
            left: mouse.left,
            right: mouse.right,
        };
        if let Some(wish) = self.guide.card(ui, buttons) {
            self.guide_wish(wish);
        }
    }

    /// Something is open that Esc closes, or a tool that it puts away.
    fn escape_is_needed(&self, ctx: &Context) -> bool {
        let tab = self.windows.fronts();
        let views = tab.iter().filter_map(|t| match t {
            Tab::View(id) => self.view(*id),
            _ => None,
        });
        Popup::is_any_open(ctx)
            || self.search.is_some()
            || self.full_screen.is_some()
            || self.report.is_some()
            || self.databases.is_shown()
            || self.preferences.is_shown()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || ctx.text_edit_focused()
            || views.into_iter().any(StudyView::needs_escape)
    }

    /// When all windows are drawn.
    pub(super) fn guide_end(&mut self, ctx: &Context) {
        let window = self.guide_window;
        if self.guide_escape && ctx.input_for(window, |i| i.key_pressed(Key::Escape)) {
            self.guide.pause();
            ctx.request_repaint();
        }
        if self.report.is_some()
            && let Some(rect) = super::report_rect(ctx)
        {
            guide::seen_at(ctx, guide::chapters::LIST, "report", rect);
        }
        guide::ring(ctx);
    }
}
