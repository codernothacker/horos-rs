//! The application: windows, tabs, and what connects the study list with the viewers.
//!
//! Later features live in `src/<feature>/`, see `feature.rs`.

mod menu;
#[cfg(test)]
mod menu_tests;
mod tabs;
mod tour;
#[cfg(test)]
mod tour_tests;

use crate::adapter;
use crate::args::Args;
use crate::arrange::workspaces::{Draft, Opened};
use crate::backup::{Backups, Completion};
use crate::browser::{self, Browser, BrowserContext, Importing, Report, Request, Thumbnails};
use crate::databases::{self, Databases, Next};
use crate::desktop;
use crate::feature::{self, Command, Feature, FeatureContext, FeatureTab, Features, Kind};
use crate::films;
use crate::flow::{Flow, Outcome};
use crate::guide::{self, Guide, practice, practice::Practice};
use crate::handout::Handout;
use crate::handover::{self, Desk, Paths, Start};
use crate::hero::Heroes;
use crate::look::{self, search::Search};
use crate::lost::{self, Lost};
use crate::opening;
use crate::place::{self, Place};
use crate::preferences::{self, Preferences};
use crate::restart::Restart;
use crate::roi::{self, Leaving};
use crate::session::{self, OpenStudy, OpenTab, OpenWindow, Session};
use crate::settings::{self, Settings};
use crate::tasks::{Message, Services, Tasks};
use crate::theme;
use crate::timing;
use crate::viewer::marked::Marked;
use crate::viewer::{Gfx, Pair, Partner, StudyView, ViewContext, ViewId, ViewRequest};
use eframe::egui::{
    self, Align, Align2, IntoAtoms as _, Layout, Ui, ViewportBuilder, ViewportCommand, ViewportId,
};
use eframe::egui_wgpu::{RenderState, WgpuError};
use egui_dock::tab_viewer::OnCloseResponse;
use egui_dock::{DockArea, DockState, Node, Split, SurfaceIndex, TabViewer};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use viewer_engine::{FrameLoader, LoaderConfig};
use viewer_library::{ImportEvent, Library, SeriesId, StudyId};
use viewer_render::memory;

/// How long closing the program waits for a running import. What is cut off then is cleaned
/// up at the next start.
const IMPORT_GRACE: Duration = Duration::from_secs(3);
/// How long it waits for the features, for example for transfers that are being cut off.
const FEATURE_GRACE: Duration = Duration::from_secs(10);
/// The same when another database is opened. Then nothing ends the threads that are left, so
/// there is more time: a listener that runs on would take images for the one before.
const CHANGE_GRACE: Duration = Duration::from_secs(60);
/// And for the copy of the database, from the time when all ROIs are saved.
const COPY_GRACE: Duration = Duration::from_secs(10);
/// Most often all has ended in this time, and the window closes without another frame.
const CLOSE_AT_ONCE: Duration = Duration::from_millis(700);
/// After that the window says what it waits for, and draws itself this often.
const CLOSE_STEP: Duration = Duration::from_millis(100);
/// Studies whose marked images are opened at once.
const MOST_MARKED: usize = 10;
/// Of the report of an import, until it was drawn once.
const REPORT_HEIGHT: f32 = 320.0;
/// Explorer starts the program once for each selected file. They are opened together when they
/// come within this time.
const MORE_FILES: Duration = Duration::from_millis(400);
/// How long a new start waits for the library. The program before may still be closing it,
/// after a restart or because the user was quick.
const LIBRARY_WAIT: Duration = Duration::from_secs(15);

pub fn run(args: &Args) -> Result<u8, String> {
    // The tour is a program without anything of the user's. It looks like the main one.
    let apart = args.unattended() || args.practice.is_some();
    // Those of a script are beside its pictures.
    let list_file = match &args.flow {
        Some(dir) => Some(dir.join("databases.json")),
        None => databases::file(apart),
    };
    let last = list_file
        .as_deref()
        .and_then(|f| databases::List::load(f).ok()?.last);
    let last = last.filter(|_| !apart);
    let (folder, listed) = match (&args.library, last) {
        (Some(folder), _) => (folder.clone(), false),
        (None, _) if args.practice.is_some() => (practice::library()?, false),
        (None, Some(last)) => (last, true),
        (None, None) => (settings::default_library()?, false),
    };
    let paths = Paths {
        open: args.open.clone(),
        import: args.import.clone(),
        link: args.address.clone(),
    };
    // Otherwise the folder has no name that others can find. The library makes it too.
    if !listed {
        let _ = std::fs::create_dir_all(&folder);
    }
    let desk = if args.unattended() || !args.restarted.is_empty() {
        Desk::wait(&folder)
    } else {
        match handover::begin(&folder, &paths)? {
            Start::HandedOver => return Ok(0),
            Start::Alone(desk) => desk,
        }
    };
    let practised = match args.practice {
        Some(_) => {
            let goes_on = !args.restarted.is_empty();
            Some(Practice::begin(&folder, args.like.as_deref(), goes_on)?)
        }
        None => None,
    };
    // A folder of the list that is refused below is not even read.
    let usable = !listed || databases::refusal(&folder).is_none();
    let session = usable.then(|| Session::take(&folder)).flatten();
    let session = session.filter(|_| !args.restarted.is_empty());
    let place_file = place::file(apart);
    if apart {
        crate::plugins::unattended();
        crate::control::unattended();
    }
    // After a lost device the session knows it, also what was changed since the start.
    let last = place_file.as_deref().and_then(Place::load);
    let last = last.filter(|_| session.is_none());
    let window = match &session {
        Some(session) => session.window,
        None => OpenWindow {
            maximised: last.is_some_and(|p| p.maximised),
            ..OpenWindow::default()
        },
    };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(if practised.is_some() {
                "Viewer - Practice"
            } else {
                "Viewer"
            })
            // Own windows inherit it.
            .with_icon(theme::program_icon())
            .with_inner_size(window.size().unwrap_or(place::USUAL))
            .with_maximized(window.maximised)
            .with_min_inner_size(place::LEAST),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: adapter::wgpu_options(args.backends, args.software, false),
        // Only colour gradients gain from it, and there are none. The renderer of the images
        // does not use it.
        dithering: false,
        ..Default::default()
    };
    let flow = match &args.flow {
        Some(dir) => Some(Flow::new(args, dir)?),
        None => None,
    };
    let outcome = flow.as_ref().map(Flow::outcome);
    let restart = Arc::new(Restart::new(args, folder.clone()));
    let for_shell = Arc::clone(&restart);
    let for_stuck = Arc::clone(&restart);
    viewer_render::wgpu::hal::patient::on_stuck(move || for_stuck.end_stuck());
    let stuck = args.stuck;
    let unattended = args.unattended();
    let tour = match (&practised, &args.practice) {
        (Some(practised), Some(chapter)) => {
            Guide::for_practice(practised.studies.clone(), chapter, unattended)
        }
        _ => Guide::for_user(unattended),
    };
    // wgpu panics in some calls when the device is lost.
    let ended = catch_unwind(AssertUnwindSafe(|| {
        eframe::run_native(
            "viewer",
            options,
            Box::new(move |cc| {
                let mut app = App::make(&cc.egui_ctx, folder, Vec::new())?;
                app.listed = listed;
                let usual = (!apart).then(settings::default_library);
                app.databases
                    .use_file(list_file, usual.and_then(Result::ok));
                app.set_guide(tour);
                app.open_library();
                app.import_at_start(paths.import, unattended);
                app.open_paths(paths.open);
                app.link = paths.link;
                app.set_desk(desk);
                let mut shell = Shell::new(cc, app, session, flow, for_shell)?;
                shell.main = place_file.zip(desktop::main_window());
                if let Some((last, (_, window))) = last.zip(shell.main.as_ref()) {
                    desktop::put(*window, &last);
                }
                if let Some(state) = cc.wgpu_render_state.as_ref().filter(|_| stuck) {
                    crate::restart::try_stuck(state.device.clone());
                }
                Ok(Box::new(shell))
            }),
        )
    }));
    timing::closing("windows gone");
    let ended = match ended {
        Err(panic) if !restart.ask() => resume_unwind(panic),
        Err(_) => return restart.start(),
        Ok(Err(_)) if restart.ask() => return restart.start(),
        Ok(ended) => ended,
    };
    ended.map_err(|e| match e {
        eframe::Error::Wgpu(WgpuError::CreateSurfaceError(e)) => {
            // For the log only. It would tell a user nothing.
            eprintln!("graphics: {e}");
            "This computer offers no graphics that the viewer can use. An update of the \
             graphics driver may help."
                .into()
        }
        e => e.to_string(),
    })?;
    if let Some(practised) = practised {
        practised.end();
    }
    outcome.as_ref().map_or(Ok(()), Outcome::result)?;
    Ok(0)
}

/// What is new about studies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum News {
    Arrived,
    Changed,
}

impl News {
    fn work(self) -> fn(&mut StudyView, Services) {
        match self {
            Self::Arrived => StudyView::follow_arrivals,
            Self::Changed => StudyView::read,
        }
    }
}

/// An answer to [`App::tell_views`].
pub struct Shown {
    /// The library that was asked, see [`App::opened`].
    opened: u64,
    news: News,
    /// These are to be told, too.
    views: Vec<ViewId>,
    /// The study that each open one is shown in.
    merged: HashMap<StudyId, StudyId>,
}

/// What eframe drives.
struct Shell {
    /// The file that remembers the place of the main window, and that window.
    main: Option<(PathBuf, desktop::Main)>,
    /// None once the device is lost.
    app: Option<App>,
    flow: Option<Flow>,
    restart: Arc<Restart>,
}

impl Shell {
    fn new(
        cc: &eframe::CreationContext,
        mut app: App,
        session: Option<Session>,
        flow: Option<Flow>,
        restart: Arc<Restart>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("eframe did not start with wgpu")?;
        let info = state.adapter.get_info();
        println!(
            "adapter: {} [{}], {:?}, surface {:?}",
            info.name, info.backend, info.device_type, state.target_format
        );
        // The main window is there, but not shown yet.
        desktop::prepare_new_windows();
        restart.watch(state, &cc.egui_ctx)?;
        app.set_gpu(state)?;
        if let Some(session) = session {
            app.restore_when_open(session);
        }
        let adapter = adapter::in_use(&info);
        look::set_software(&cc.egui_ctx, adapter.software());
        look::more_letters(&cc.egui_ctx);
        if let Some(flow) = &flow {
            let name = format!("{} [{}]", info.name, info.backend);
            flow.set_adapter(name, adapter.software(), crate::bench::plain_area(state)?);
        }
        Ok(Self {
            main: None,
            app: Some(app),
            flow,
            restart,
        })
    }

    /// When the user wants another database and all work for the first one has ended.
    fn change_database(&mut self, ctx: &egui::Context) {
        if !self.app.as_ref().is_some_and(App::can_change) {
            return;
        }
        let Some(app) = self.app.take() else {
            return;
        };
        match app.change(ctx) {
            Ok(app) => {
                self.restart.set_library(app.folder().to_owned());
                self.restart.note(app.session());
                self.app = Some(app);
            }
            Err(e) => {
                crate::report_error(&format!("The program has to end: {e}"), self.flow.is_some());
                std::process::exit(1);
            }
        }
    }

    /// The device is lost: notes what is open, closes everything and starts the program again.
    fn start_again(&mut self) -> ! {
        if let Some(mut app) = self.app.take() {
            self.restart.note(app.session());
            app.close();
        }
        if let Some(flow) = &mut self.flow {
            flow.hand_over();
        }
        let code = self.restart.start().unwrap_or_else(|message| {
            crate::report_error(&message, self.flow.is_some());
            1
        });
        // Not through eframe, which would draw once more.
        std::process::exit(code.into())
    }
}

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.flow.is_some() {
            crate::flow::add_events(ctx, input);
        }
    }

    /// Also runs while the windows are hidden, so imports and results go on.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(seconds) = frame.info().cpu_usage {
            timing::record("frame", f64::from(seconds) * 1e3);
        }
        if let Some(app) = &mut self.app {
            timing::timed("logic", || app.logic(ctx));
            if let Some(flow) = &mut self.flow {
                // Makes files for some steps, and is a part of the frame.
                timing::timed("flow", || flow.tick(app, ctx));
            }
            // Before anything is drawn, as egui panics when it draws with a lost device.
            let lost = timing::timed("lost", || self.restart.ask());
            if !app.device_lost && !lost {
                self.restart.note(app.session());
                self.change_database(ctx);
                return;
            }
        }
        self.start_again();
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let Some(app) = &mut self.app else {
            return;
        };
        let ctx = ui.ctx().clone();
        timing::timed("ui", || app.ui(ui));
        if let Some(flow) = &mut self.flow {
            flow.drawn(app, &ctx);
        }
    }

    fn on_exit(&mut self) {
        self.restart.closing();
        // It is still there, though perhaps not on the screen any more.
        if let Some((file, window)) = &self.main
            && let Some(place) = desktop::place(*window)
            && let Err(e) = place.save(file)
        {
            eprintln!("the place of the window: {e}");
        }
        if let Some(app) = &mut self.app {
            app.close();
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::PANEL.to_normalized_gamma_f32()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Studies,
    View(ViewId),
    Feature(FeatureTab),
}

impl Tab {
    /// The native window, when the tab has one.
    fn viewport(self) -> ViewportId {
        match self {
            Tab::Studies => ViewportId::ROOT,
            Tab::View(view) => ViewportId::from_hash_of(("view", view)),
            Tab::Feature(tab) => tab.viewport(),
        }
    }
}

/// Which tabs are in the main window and which have a native window. Every one is in exactly one place.
struct Windows {
    dock: DockState<Tab>,
    torn_off: Vec<Tab>,
    /// Of native windows that were open before a restart.
    sizes: Vec<(Tab, OpenWindow)>,
}

impl Windows {
    fn new() -> Self {
        Self {
            dock: DockState::new(vec![Tab::Studies]),
            torn_off: Vec::new(),
            sizes: Vec::new(),
        }
    }

    fn show_tab(&mut self, tab: Tab) {
        if let Some(path) = self.dock.find_tab(&tab) {
            let _ = self.dock.set_active_tab(path);
            self.dock.set_focused_node_and_surface(path.node_path());
        } else {
            self.dock.push_to_first_leaf(tab);
        }
    }

    /// Puts a tab over another one, if both are in the main window.
    fn show_over(&mut self, tab: Tab, over: Tab) {
        let (Some(path), Some(_)) = (self.dock.find_tab(&tab), self.dock.find_tab(&over)) else {
            return;
        };
        self.dock.remove_tab(path);
        if let Some(path) = self.dock.find_tab(&over) {
            self.dock.set_focused_node_and_surface(path.node_path());
            self.dock.push_to_focused_leaf(tab);
        }
    }

    /// Puts a tab to the right of another one, if both are in the main window.
    fn show_beside(&mut self, tab: Tab, of: Tab) {
        let (Some(path), Some(_)) = (self.dock.find_tab(&tab), self.dock.find_tab(&of)) else {
            return;
        };
        if !self.are_beside(tab, of) {
            self.dock.remove_tab(path);
            if let Some(path) = self.dock.find_tab(&of) {
                let new = Node::leaf(tab);
                self.dock.split(path.node_path(), Split::Right, 0.5, new);
            }
        }
        for tab in [tab, of] {
            self.show_tab(tab);
        }
    }

    /// Whether both are in the main window and neither is behind the other.
    fn are_beside(&self, a: Tab, b: Tab) -> bool {
        let path = |t: Tab| self.dock.find_tab(&t).map(|p| p.node_path());
        path(a).is_some() && path(b).is_some() && path(a) != path(b)
    }

    fn remove(&mut self, tab: Tab) {
        self.torn_off.retain(|t| *t != tab);
        self.sizes.retain(|s| s.0 != tab);
        if let Some(path) = self.dock.find_tab(&tab) {
            self.dock.remove_tab(path);
        }
    }

    fn tear_off(&mut self, tab: Tab) {
        if let Some(path) = self.dock.find_tab(&tab) {
            self.dock.remove_tab(path);
            self.torn_off.push(tab);
        }
    }

    fn dock(&mut self, tab: Tab) {
        if self.torn_off.contains(&tab) {
            self.torn_off.retain(|t| *t != tab);
            self.show_tab(tab);
        }
    }

    /// egui_dock can only float a tab inside the main window. Tabs dropped outside the dock
    /// get a native window instead.
    fn adopt_floating(&mut self) {
        let floating: Vec<Tab> = self
            .dock
            .iter_all_tabs()
            .filter(|(path, _)| path.surface != SurfaceIndex::main())
            .map(|(_, tab)| *tab)
            .collect();
        for tab in floating {
            match tab {
                Tab::View(_) | Tab::Feature(_) => self.tear_off(tab),
                Tab::Studies => {
                    if let Some(path) = self.dock.find_tab(&tab) {
                        self.dock.remove_tab(path);
                    }
                    self.dock.push_to_first_leaf(tab);
                }
            }
        }
    }

    /// The tabs of the main window that are not behind others, from left to right.
    fn fronts(&self) -> Vec<Tab> {
        let leaves = self.dock.iter_leaves();
        let fronts = leaves.filter_map(|(_, leaf)| leaf.tabs().get(leaf.active.0));
        fronts.copied().collect()
    }

    /// Nothing is behind the studies but the list, so that no strip with tabs is needed.
    fn needs_no_strip(&self) -> bool {
        let mut leaves = self.dock.iter_leaves();
        leaves.all(|(_, leaf)| {
            let others = leaf.tabs().iter().filter(|t| **t != Tab::Studies);
            let front = leaf.tabs().get(leaf.active.0);
            matches!(front, Some(Tab::View(_))) && others.count() == 1
        })
    }

    /// The tab that gets the keys pressed in the main window.
    fn focused(&mut self) -> Option<Tab> {
        if let Some((_, tab)) = self.dock.find_active_focused() {
            return Some(*tab);
        }
        let leaf = self.dock.iter_leaves().next()?.1;
        leaf.tabs().get(leaf.active.0).copied()
    }
}

enum Shelf {
    Opening,
    Open(Library),
    /// Its database is not complete. Asks what to do.
    Lost(Lost),
    /// It is upgraded without a copy only if the user wants it.
    NoCopy(String),
    Failed(String),
}

pub struct App {
    pub databases: Databases,
    pub guide: Guide,
    /// Where the card of the tour is.
    guide_window: ViewportId,
    /// What a step needs in front, until it is there.
    guide_goes: Option<guide::At>,
    /// In this frame Esc would stop the tour.
    guide_escape: bool,
    /// Another one in tests.
    pub start_tour: fn(Option<&str>, &std::path::Path) -> Result<(), String>,
    pub preferences: Preferences,
    /// The folder is from the list, so nothing new is made there.
    pub listed: bool,
    /// Opened already, and held until this one has ended.
    next: Option<Next>,
    /// Chosen in the list of all tabs.
    wanted_tab: Option<Tab>,
    /// All work has ended, and the next one can begin.
    ended: bool,
    /// The window that shows its menu bar for now.
    menu_window: Option<ViewportId>,
    /// While Alt is down: whether nothing else was pressed with it, and in which window.
    alt: Option<(ViewportId, bool)>,
    /// Two studies side by side have their controls together: over the whole main window, with
    /// the tools for this view.
    stage: Option<(egui::Rect, ViewId)>,
    /// Tabs are beside each other, so that it has to be seen which one has the keys.
    several_fronts: bool,
    folder: PathBuf,
    shelf: Shelf,
    /// Another number for each library that was opened, in the whole process.
    opened: u64,
    /// The studies that the open ones are shown in, as far as something was merged since then.
    merged: HashMap<StudyId, StudyId>,
    /// Questions about it that are on their way.
    merges_asked: usize,
    settings: Settings,
    tasks: Tasks,
    loader: FrameLoader,
    thumbnails: Thumbnails,
    heroes: Heroes,
    pub gfx: Option<Arc<Gfx>>,
    gpu: Option<RenderState>,
    /// About an adapter that is not the best kind: a short text and an explanation.
    pub graphics_note: Option<(String, String)>,
    pub browser: Browser,
    importing: Option<Importing>,
    pub report: Option<Report>,
    /// Shown when the one before has been closed.
    later_reports: VecDeque<Report>,
    /// The user wants to see `report` although images are open.
    show_report: bool,
    /// Text on images, in viewer and MPR, see [`Settings::share_text`].
    text_shown: bool,
    /// The last one with problems, after it was closed.
    closed_report: Option<Report>,
    /// An address that Windows gave to the program. It waits for the library.
    link: Option<String>,
    /// Paths to import as soon as that is possible.
    import_next: Vec<PathBuf>,
    /// Chosen by the user, and perhaps with a DICOMDIR.
    media_next: Vec<PathBuf>,
    /// Paths to import and to show then, and when the last of them came.
    open_next: Vec<PathBuf>,
    open_asked: Option<Instant>,
    /// Those that are being imported now.
    opening: Option<Vec<PathBuf>>,
    /// The study in them is looked for.
    opens: bool,
    /// Hears of other starts of the program.
    desk: Option<Desk>,
    picking: bool,
    /// Something went wrong that the user should know.
    pub trouble: Option<String>,
    /// Something that the user should know, but nothing is wrong now.
    pub notice: Option<String>,
    /// Where the copy of a library is that was upgraded. Too long for the status bar.
    pub copy_notice: Option<String>,
    /// To be opened as soon as the library is.
    restoring: Option<Session>,
    /// Somebody noticed it before the device was asked.
    device_lost: bool,
    /// Taken from the memory for images, for the videos that are open.
    film_bytes: usize,
    /// Of the main window.
    window: OpenWindow,
    /// For graphics memory, when the settings name none.
    budget: Option<u64>,
    views: BTreeMap<u32, StudyView>,
    next_view: u32,
    /// Studies that are compared.
    pairs: Vec<Pair>,
    windows: Windows,
    /// Times that own windows were drawn.
    pub window_passes: u64,
    /// Milliseconds that it took to make each own window, without its first picture.
    pub windows_made: Vec<f64>,
    shown_windows: Vec<Tab>,
    /// Asks for a folder. Another one in tests.
    pub folder_dialog: fn(&Tasks) -> Result<(), String>,
    pub files_dialog: fn(&Tasks) -> Result<(), String>,
    /// The study that was in front last.
    last_view: Option<ViewId>,
    width: f32,
    /// The command search, and the window that it is in.
    search: Option<(ViewportId, Search)>,
    /// The tab that covers the screen, and whether the system has done that already.
    full_screen: Option<(Tab, bool)>,
    pub features: Features,
    pub handout: Handout,
    pub backups: Backups,
    completion: Completion,
    /// Since when the program waits for work before it ends.
    closing: Option<Instant>,
    /// Since then the last copy of the database is made.
    copying: Option<Instant>,
}

impl App {
    pub fn new(
        ctx: &egui::Context,
        folder: PathBuf,
        import: Vec<PathBuf>,
    ) -> std::io::Result<Self> {
        let mut app = Self::make(ctx, folder, import)?;
        app.open_library();
        Ok(app)
    }

    /// The program without its library.
    pub fn make(
        ctx: &egui::Context,
        folder: PathBuf,
        import: Vec<PathBuf>,
    ) -> std::io::Result<Self> {
        theme::apply(ctx);
        let tasks = Tasks::new(ctx)?;
        let repaint = ctx.clone();
        let loader = FrameLoader::new(
            Arc::new(films::source()),
            LoaderConfig::default(),
            move || repaint.request_repaint_of(ViewportId::ROOT),
        )?;
        Ok(Self {
            databases: Databases::new(&tasks, folder.clone()),
            guide: Guide::default(),
            guide_window: ViewportId::ROOT,
            guide_goes: None,
            guide_escape: false,
            start_tour: if cfg!(test) {
                |_, _| Ok(())
            } else {
                practice::start
            },
            preferences: Preferences::new(&tasks),
            listed: false,
            next: None,
            ended: false,
            shelf: Shelf::Opening,
            opened: 0,
            merged: HashMap::new(),
            merges_asked: 0,
            settings: Settings::default(),
            loader,
            thumbnails: Thumbnails::new(ctx)?,
            heroes: Heroes::default(),
            gfx: None,
            gpu: None,
            graphics_note: None,
            browser: Browser::new(),
            importing: None,
            report: None,
            later_reports: VecDeque::new(),
            show_report: false,
            text_shown: true,
            closed_report: None,
            link: None,
            import_next: import,
            media_next: Vec::new(),
            open_next: Vec::new(),
            open_asked: None,
            opening: None,
            opens: false,
            desk: None,
            picking: false,
            trouble: None,
            notice: None,
            copy_notice: None,
            restoring: None,
            device_lost: false,
            film_bytes: 0,
            window: OpenWindow::default(),
            budget: None,
            views: BTreeMap::new(),
            next_view: 1,
            pairs: Vec::new(),
            windows: Windows::new(),
            window_passes: 0,
            windows_made: Vec::new(),
            shown_windows: Vec::new(),
            folder_dialog,
            files_dialog,
            last_view: None,
            width: 0.0,
            search: None,
            menu_window: None,
            alt: None,
            stage: None,
            several_fronts: false,
            full_screen: None,
            wanted_tab: None,
            features: Features::default(),
            handout: Handout::default(),
            backups: Backups::default(),
            completion: Completion::default(),
            closing: None,
            copying: None,
            folder,
            tasks,
        })
    }

    /// Everything that belonged to the former library has ended, and only the window is the same.
    pub fn can_change(&self) -> bool {
        self.ended && self.next.is_some()
    }

    /// Ends this one, and gives the one for the next library.
    pub fn change(mut self, ctx: &egui::Context) -> std::io::Result<Self> {
        let next = self.next.take();
        let former = self.library().map(|l| l.root().to_owned());
        self.close();
        let before = std::mem::take(&mut self.folder);
        let gpu = self.gpu.take();
        let list = self.databases.keep();
        let dialogs = (self.folder_dialog, self.files_dialog);
        let (tour, start) = (std::mem::take(&mut self.guide), self.start_tour);
        // Work that took too long is still there and must not write for it any more.
        if let Some(former) = former {
            roi::Book::end(&former);
        }
        // The images, threads and pages of the former library go first, and then its lock.
        drop(self);
        films::films().close();
        crate::viewer::arranged::forget_all();
        // What was remembered for places on the screen can be about its studies.
        let software = look::is_software(ctx);
        ctx.data_mut(|d| d.clear());
        egui::Popup::close_all(ctx);
        look::set_software(ctx, software);
        let Some(Next { folder, library }) = next else {
            return Err(std::io::ErrorKind::NotFound.into());
        };
        let mut app = Self::make(ctx, folder.clone(), Vec::new())?;
        app.listed = true;
        if let Some(gpu) = &gpu {
            app.set_gpu(gpu)?;
        }
        (app.folder_dialog, app.files_dialog) = dialogs;
        (app.guide, app.start_tour) = (tour, start);
        app.databases.go_on(list, &before);
        app.notice = Some(format!("\"{}\" is open now.", app.databases.name()));
        app.set_desk(Desk::wait(&folder));
        roi::Book::begin(library.root());
        app.tasks.bus.send(Message::Library(Ok(library)));
        Ok(app)
    }

    /// Begins to end everything for this library.
    fn leave_for(&mut self, next: Next) {
        self.next = Some(next);
        self.set_full_screen(None);
        self.browser.stop_for_good();
        self.begin_close();
    }

    // What the buttons of the window with the databases do, for scripts.

    pub fn agree_to_change(&mut self) {
        if let Some(next) = self.databases.agree() {
            self.leave_for(next);
        }
    }

    pub fn add_database(&mut self, folder: PathBuf) {
        self.databases.add(folder, &self.tasks);
    }

    pub fn make_database(&mut self) {
        if let Some(folder) = self.databases.asks_new() {
            let settings = Box::new(self.settings.clone());
            self.databases.open(folder, Some(settings), &self.tasks);
        }
    }

    /// What ends when another database is opened.
    fn ends(&self) -> Vec<String> {
        let mut ends = Vec::new();
        let features = Kind::ALL.iter().map(|k| self.features.get(*k));
        for what in features.clone().filter_map(Feature::serves) {
            ends.push(format!("{what}: until this database is opened again"));
        }
        if self.importing.is_some() || self.has_waiting_files() {
            ends.push("The import: what is copied already stays, and it can be repeated".into());
        }
        let work = features.flat_map(Feature::activity);
        for work in work.chain(self.browser.activities()) {
            ends.push(format!("{}: {}", work.title, work.detail));
        }
        if self.browser.is_changing() {
            ends.push("Changes to the studies: what has begun is finished first".into());
        }
        let own = Kind::ALL.iter().flat_map(|k| {
            let tabs = self.windows.dock.iter_all_tabs().map(|t| *t.1);
            let tabs = tabs.chain(self.windows.torn_off.iter().copied());
            tabs.filter(move |t| matches!(t, Tab::Feature(tab) if tab.0 == *k))
        });
        let (views, tabs) = (self.views.len(), own.count());
        let text = |n: usize, one: &str, more: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {more}"),
        };
        if views > 0 {
            let views = text(views, "open study", "open studies");
            ends.push(format!("{views}: ROIs are saved first"));
        }
        if tabs > 0 {
            ends.push(text(tabs, "other open tab", "other open tabs"));
        }
        ends
    }

    fn has_waiting_files(&self) -> bool {
        !self.import_next.is_empty() || !self.media_next.is_empty() || !self.open_next.is_empty()
    }

    pub fn open_library(&mut self) {
        self.open_library_with(Library::open_within);
    }

    fn open_library_with(
        &mut self,
        open: fn(PathBuf, Duration) -> viewer_library::Result<Library>,
    ) {
        self.shelf = Shelf::Opening;
        let (folder, listed) = (self.folder.clone(), self.listed);
        let started = self.tasks.detached("library-open", move |bus| {
            use viewer_library::Error as E;
            if let Some(why) = databases::refusal(&folder).filter(|_| listed) {
                bus.send(Message::Library(Err(why)));
                return;
            }
            let library = open(folder, LIBRARY_WAIT);
            if let Ok(library) = &library {
                roi::Book::begin(library.root());
            }
            if let Err(e @ (E::NoRoomForCopy { .. } | E::NoCopy(_))) = &library {
                bus.send(Message::NoCopy(e.to_string()));
                return;
            }
            bus.send(Message::Library(library.map_err(|e| {
                match e {
                viewer_library::Error::InUse => {
                    "Another copy of the viewer is running and uses it. Use that one, or close it \
                     and try again."
                        .into()
                }
                e => e.to_string(),
            }
            })));
        });
        if let Err(e) = started {
            self.shelf = Shelf::Failed(e);
        }
    }

    /// Before the library is open.
    pub fn set_gpu(&mut self, state: &RenderState) -> std::io::Result<()> {
        self.gfx = Some(Arc::new(Gfx::new(state, self.tasks.bus.ctx())?));
        self.gpu = Some(state.clone());
        let info = state.adapter.get_info();
        self.graphics_note = adapter::in_use(&info).note();
        self.budget = Some(adapter::memory_budget(&info));
        // A processor would need all of its time for the large pictures.
        let fast = !adapter::in_use(&info).software();
        let device = fast.then(|| (state.device.clone(), state.queue.clone()));
        self.heroes.set_gpu(device);
        memory::set_budget(self.budget);
        Ok(())
    }

    /// The setting, within limits that let the program work.
    fn use_memory_setting(&self) {
        if let Some(budget) = self.budget {
            let mb = self.settings.program.graphics_memory_mb;
            let bytes = mb.map(|mb| u64::from(mb.max(256)) << 20);
            memory::set_budget(Some(bytes.unwrap_or(budget)));
        }
    }

    /// What is open, for [`Self::restore`] after a new start.
    pub fn session(&self) -> Session {
        if let Some(waiting) = &self.restoring {
            return waiting.clone();
        }
        let own_window = |tab: &Tab| {
            self.windows.torn_off.contains(tab).then(|| {
                let ctx = self.tasks.bus.ctx();
                ctx.input_for(tab.viewport(), |i| open_window(i.viewport()))
            })
        };
        let mut session = Session {
            window: self.window,
            import_stopped: self.importing.is_some()
                || !self.import_next.is_empty()
                || !self.media_next.is_empty()
                || !self.open_next.is_empty(),
            ..Default::default()
        };
        for pair in &self.pairs {
            let place = |id: ViewId| self.views.keys().position(|v| *v == id.0);
            if let (Some(a), Some(b)) = (place(pair.views[0]), place(pair.views[1])) {
                let [first, second] = pair.views.map(Tab::View);
                let beside = self.windows.are_beside(first, second);
                session.pairs.push(pair.save([a, b], beside));
            }
        }
        let mut order = Vec::new();
        for view in self.views.values() {
            let tab = Tab::View(view.id);
            order.push(tab);
            session.studies.push(OpenStudy {
                view: view.save(),
                own_window: own_window(&tab),
            });
        }
        let docked = self.windows.dock.iter_all_tabs().map(|t| *t.1);
        for tab in docked.chain(self.windows.torn_off.iter().copied()) {
            if let Tab::Feature(FeatureTab(kind, number)) = tab {
                order.push(tab);
                session.tabs.push(OpenTab {
                    feature: session::name(kind),
                    number,
                    own_window: own_window(&tab),
                });
            }
        }
        for kind in Kind::ALL {
            let saved = self.features.get(*kind).save();
            if !saved.is_null() {
                session.features.insert(session::name(*kind), saved);
            }
        }
        let leaf = self.windows.dock.iter_leaves().next();
        let front = leaf.and_then(|(_, leaf)| leaf.tabs().get(leaf.active.0));
        session.front = front.and_then(|tab| order.iter().position(|t| t == tab));
        session
    }

    /// Call before the first frame.
    pub fn restore_when_open(&mut self, session: Session) {
        self.restoring = Some(session);
    }

    /// Opens what was open before a restart.
    pub fn restore(&mut self, session: Session) {
        let mut text =
            "The graphics device stopped working, so the program started again.".to_owned();
        if session.import_stopped {
            text += " A running import was stopped. What it had copied is in the library.";
        }
        self.show_session(session);
        self.notice = Some(text);
    }

    /// What does not exist any more is left out.
    fn show_session(&mut self, session: Session) {
        let mut order = Vec::new();
        for mut open in session.studies {
            if let Some(library) = self.library() {
                open.view.follow_order(library);
            }
            let study = open.view.study();
            let was_open = study.is_some_and(|study| self.view_of(study).is_some());
            let id = study.and_then(|study| self.open(study, None));
            if let Some(view) = id.and_then(|id| self.views.get_mut(&id.0)) {
                view.restore(open.view);
            }
            if let Some(id) = id.filter(|_| was_open) {
                self.with_view(id, StudyView::read);
            }
            order.push((id.map(Tab::View), open.own_window));
        }
        self.with_features(|features, cx| {
            for kind in Kind::ALL {
                if let Some(saved) = session.features.get(&session::name(*kind)) {
                    features.get_mut(*kind).restore(saved, cx);
                }
            }
        });
        for open in session.tabs {
            let tab = open.tab().map(Tab::Feature);
            if let Some(tab) = tab {
                self.windows.show_tab(tab);
            }
            order.push((tab, open.own_window));
        }
        for (tab, own_window) in &order {
            if let (Some(tab), Some(window)) = (tab, own_window) {
                self.windows.sizes.push((*tab, *window));
                self.tear_off_tab(*tab);
            }
        }
        for saved in &session.pairs {
            let view = |i: usize| match order.get(saved.studies[i])?.0? {
                Tab::View(id) => Some(id),
                _ => None,
            };
            if let (Some(a), Some(b)) = (view(0), view(1))
                && a != b
            {
                self.end_link(a);
                self.end_link(b);
                self.pairs.push(Pair::restored([a, b], saved));
                if saved.beside {
                    self.windows.show_beside(Tab::View(b), Tab::View(a));
                }
            }
        }
        let front = session.front.and_then(|i| order.get(i)?.0);
        self.show(front.unwrap_or(Tab::Studies));
    }

    /// The study whose patient a workspace is about, when it is saved from this view.
    fn study_for_workspace(&self, view: Option<ViewId>) -> Option<&StudyView> {
        let last = view.or(self.last_view);
        let known = last.and_then(|id| self.views.get(&id.0));
        known.or_else(|| self.views.values().next())
    }

    pub fn save_workspace_from(&mut self, view: Option<ViewId>) {
        let Some(view) = self.study_for_workspace(view) else {
            return;
        };
        let (study, about) = (view.study, view.title());
        let s = &self.settings.viewer;
        let draft = Draft {
            session: self.session(),
            study,
            sync: [s.sync_position, s.sync_window, s.sync_zoom],
        };
        self.features.arrange.begin_workspace(draft, about);
        self.request(feature::Request::Show(FeatureTab(
            Kind::Arrange,
            crate::arrange::WORKSPACES,
        )));
    }

    /// Everything else with images is closed before, so that no other patient stays beside it.
    /// Only a study whose ROIs are not saved yet stays until that is decided.
    fn open_workspace(&mut self, opened: Opened) {
        let Opened {
            mut session,
            sync,
            notes,
        } = opened;
        self.set_full_screen(None);
        let wanted: Vec<_> = session
            .studies
            .iter()
            .filter_map(|s| s.view.study())
            .collect();
        let others = self.views.values().filter(|v| !wanted.contains(&v.study));
        let others: Vec<ViewId> = others.map(|v| v.id).collect();
        for view in others {
            self.view_request(view, ViewRequest::Close);
        }
        let docked = self.windows.dock.iter_all_tabs().map(|t| *t.1);
        let tabs: Vec<Tab> = docked
            .chain(self.windows.torn_off.iter().copied())
            .collect();
        for tab in tabs {
            if let Tab::Feature(tab @ FeatureTab(Kind::Mpr | Kind::Cpr | Kind::Volume3d, _)) = tab {
                self.close_feature_tab(tab);
            }
        }
        // Perhaps it was saved at a larger screen.
        let ctx = self.tasks.bus.ctx();
        let screen = ctx.input_for(ViewportId::ROOT, |i| i.viewport().monitor_size);
        let windows = session.studies.iter_mut().map(|s| &mut s.own_window);
        let windows = windows.chain(session.tabs.iter_mut().map(|t| &mut t.own_window));
        if let Some(screen) = screen {
            for window in windows.flatten() {
                window.fit([screen.x, screen.y]);
            }
        }
        if let Some([position, window, zoom]) = sync {
            let s = &mut self.settings.viewer;
            (s.sync_position, s.sync_window, s.sync_zoom) = (position, window, zoom);
        }
        self.show_session(session);
        self.notice = (!notes.is_empty()).then(|| notes.join(" "));
    }

    // Commands, used by the widgets, the tests and `--flow`.

    /// Those of the status bar.
    pub fn close_messages(&mut self) {
        (self.trouble, self.notice) = (None, None);
    }

    pub fn import(&mut self, paths: Vec<PathBuf>) {
        let paths = self.may_open(paths);
        self.import_next.extend(paths);
    }

    /// What a person has chosen. A folder may have a DICOMDIR, and then the user can choose
    /// from it. Without one it is imported as it is.
    fn import_chosen(&mut self, paths: Vec<PathBuf>) {
        let paths = self.may_open(paths);
        self.media_next.extend(paths);
    }

    /// From the command line. In a script nobody is there to choose.
    pub fn import_at_start(&mut self, paths: Vec<PathBuf>, script: bool) {
        match script {
            true => self.import(paths),
            false => self.import_chosen(paths),
        }
    }

    /// Imports the paths and shows what is in them.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        let paths = self.may_open(paths);
        self.open_next.extend(paths);
    }

    pub fn set_desk(&mut self, desk: Option<Desk>) {
        if let Some(desk) = &desk {
            desk.wakes(self.tasks.bus.ctx());
        }
        self.desk = desk;
    }

    /// What a link asks for is looked up, and the user is asked.
    pub fn open_link(&mut self, link: &str) {
        match viewer_control::address(link) {
            Ok(order) => self.request(feature::Request::To(Kind::Control, Command::Link(order))),
            Err(_) => {
                let text = "A link was not understood, so nothing was opened.";
                self.trouble = Some(text.into());
            }
        }
    }

    /// Another start of the program has ended in favour of this one.
    fn take_handed_over(&mut self) {
        if matches!(self.shelf, Shelf::Open(_))
            && let Some(link) = self.link.take()
        {
            self.open_link(&link);
        }
        let arrived: Vec<Paths> = match &self.desk {
            Some(desk) if self.closing.is_none() => desk.inbox.try_iter().collect(),
            _ => return,
        };
        if arrived.is_empty() {
            return;
        }
        if self.guide.is_practice() {
            self.guide.called();
        }
        for paths in arrived {
            if !paths.open.is_empty() {
                self.open_asked = Some(Instant::now());
            }
            self.open_paths(paths.open);
            self.import_chosen(paths.import);
            self.link = paths.link.or(self.link.take());
        }
        let ctx = self.tasks.bus.ctx();
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }

    /// What to import now, if anything. What the user wants to see goes first.
    fn next_import(&mut self) -> Option<Vec<PathBuf>> {
        if self.importing.is_some() {
            return None;
        }
        let more = self
            .open_asked
            .map(|a| MORE_FILES.saturating_sub(a.elapsed()));
        if let Some(wait) = more.filter(|w| !w.is_zero()) {
            self.tasks.bus.ctx().request_repaint_after(wait);
        } else if !self.open_next.is_empty() {
            self.open_asked = None;
            let paths = std::mem::take(&mut self.open_next);
            self.opening = Some(paths.clone());
            return Some(paths);
        }
        let paths = std::mem::take(&mut self.import_next);
        (!paths.is_empty()).then_some(paths)
    }

    /// Looks for the study of files that were to be opened.
    fn imported_to_open(&mut self, paths: Vec<PathBuf>, report: Report) {
        let Shelf::Open(library) = &self.shelf else {
            return;
        };
        let library = library.clone();
        let started = self.tasks.detached("opening", move |bus| {
            let failed = report.issues.iter().map(|i| i.path.clone()).collect();
            let known = &report.summary.studies;
            let study = opening::only_study(&library, &paths, known, &failed);
            bus.send(Message::Opened(study, report));
        });
        match started {
            Ok(()) => self.opens = true,
            Err(e) => self.trouble = Some(format!("The study could not be opened: {e}")),
        }
    }

    fn add_report(&mut self, report: Report) {
        // An import by the tour itself. What went wrong has to be seen all the same.
        if self.guide.quiet > 0 {
            self.guide.quiet -= 1;
            if !has_problems(&report) {
                return;
            }
        }
        self.guide.reports += 1;
        // The one before stays until it has been read.
        if self.report.is_none() {
            self.report = Some(report);
        } else {
            self.later_reports.push_back(report);
        }
    }

    /// By the user: what the program has made for it is not wanted any more. At the end of the
    /// program it stays for the next start.
    pub fn give_up_import(&mut self) {
        if let Shelf::Open(library) = &self.shelf {
            let waiting = crate::browser::incoming::among(library.root(), &self.import_next);
            self.forget_made(waiting);
        }
        if let Some(importing) = &mut self.importing {
            importing.given_up = true;
        }
        self.cancel_import();
    }

    fn forget_made(&self, folders: Vec<PathBuf>) {
        if folders.is_empty() {
            return;
        }
        let forget = move |_: &_| {
            for folder in folders {
                let _ = std::fs::remove_dir_all(folder);
            }
        };
        let _ = self.tasks.detached("import-files", forget);
    }

    pub fn cancel_import(&mut self) {
        self.import_next.clear();
        self.media_next.clear();
        self.open_next.clear();
        if let Some(importing) = &mut self.importing {
            importing.cancel();
        }
    }

    /// Opens a study, or shows it when it is open already.
    pub fn open(&mut self, study: StudyId, series: Option<SeriesId>) -> Option<ViewId> {
        let study = match &self.shelf {
            Shelf::Open(library) => library.shown_in(study),
            _ => study,
        };
        // Another study would stay behind the one that covers the screen.
        let covering = self.full_screen.map(|f| f.0);
        let same = |v: &StudyView| v.study == study && covering == Some(Tab::View(v.id));
        if !self.views.values().any(same) {
            self.set_full_screen(None);
        }
        let Shelf::Open(library) = &self.shelf else {
            return None;
        };
        let services = Services {
            library,
            tasks: &self.tasks,
            loader: &self.loader,
        };
        if let Some(view) = self.views.values_mut().find(|v| v.study == study) {
            let id = view.id;
            if let Some(series) = series {
                view.show_series(0, series, services);
                view.activate(0);
            }
            self.show(Tab::View(id));
            return Some(id);
        }
        let id = ViewId(self.next_view);
        self.next_view += 1;
        let mut view = StudyView::open(id, study, series, services);
        view.hang_by(&self.settings.viewer.protocols);
        self.views.insert(id.0, view);
        self.windows.show_tab(Tab::View(id));
        Some(id)
    }

    /// Looks which of the studies have such images, and then shows them, each study in its own
    /// view: images of several patients are never mixed.
    pub fn open_marked(&mut self, marked: Marked, studies: Vec<StudyId>, within: Option<SeriesId>) {
        let Shelf::Open(library) = &self.shelf else {
            return;
        };
        self.trouble = None;
        let library = library.clone();
        // What was drawn a moment ago may not be saved yet.
        let views = self.views.values();
        let mut drawn: HashMap<StudyId, _> = views
            .filter_map(|v| Some((v.study, v.rois().drawn_on()?)))
            .collect();
        self.tasks.query(move |bus| {
            let found = studies.into_iter().filter_map(|study| {
                match marked.find(&library, study, within, drawn.remove(&study)) {
                    Ok(images) => (!images.is_empty()).then_some(Ok(study)),
                    Err(e) => Some(Err(e)),
                }
            });
            let found = found.take(MOST_MARKED + 1).collect();
            bus.send(Message::Marked(marked, within, found));
        });
    }

    fn other_patient(&mut self, id: ViewId, next: bool, found: Result<Option<StudyId>, String>) {
        // Closed meanwhile.
        if !self.views.contains_key(&id.0) {
            return;
        }
        match found {
            Ok(Some(study)) => {
                // The earlier study that a protocol has opened would stay beside another patient.
                let of_protocol = |v: &ViewId| self.views.get(&v.0).is_some_and(|v| v.came_along());
                let partner = self.pair_of(id).map(|p| p.other(id));
                let partner = partner.filter(|p| of_protocol(p) || of_protocol(&id));
                if let Some(partner) = partner {
                    self.view_request(partner, ViewRequest::Close);
                }
                self.open(study, None);
                self.view_request(id, ViewRequest::Close);
            }
            Ok(None) => {
                let which = if next { "after" } else { "before" };
                let text = format!("There is no patient {which} this one in the list.");
                self.request(feature::Request::Trouble(text));
            }
            Err(e) => {
                let text = format!("The list cannot be read: {e}");
                self.request(feature::Request::Trouble(text));
            }
        }
    }

    fn marked_found(
        &mut self,
        marked: Marked,
        within: Option<SeriesId>,
        found: Result<Vec<StudyId>, String>,
    ) {
        let found = match found {
            Ok(found) => found,
            Err(e) => {
                self.trouble = Some(format!("The images were not found: {e}"));
                return;
            }
        };
        if self.closing.is_some() {
            return;
        }
        if found.is_empty() {
            self.trouble = Some(marked.none_text().into());
        }
        for study in found.iter().take(MOST_MARKED) {
            self.open(*study, Some(marked.id(within)));
        }
        if found.len() > MOST_MARKED {
            self.trouble = Some(format!(
                "Only the first {MOST_MARKED} studies with such images were opened."
            ));
        }
    }

    pub fn close_view(&mut self, id: ViewId) {
        self.leave_full_screen(Tab::View(id));
        self.windows.remove(Tab::View(id));
        self.views.remove(&id.0);
        self.end_link(id);
        if self.views.is_empty() {
            films::films().close();
        }
    }

    /// The studies are scrolled together from now on, as far as their positions allow it. A
    /// study that was linked with another one leaves that.
    pub fn link(&mut self, first: ViewId, second: ViewId) {
        let open = |id: ViewId| self.views.contains_key(&id.0);
        if first == second || !open(first) || !open(second) {
            return;
        }
        // The new one takes the place of the one before, instead of a third column.
        if let Some(before) = self.pair_of(first).map(|p| Tab::View(p.other(first)))
            && self.windows.are_beside(before, Tab::View(first))
            && !self.windows.are_beside(Tab::View(second), Tab::View(first))
        {
            self.windows.show_over(Tab::View(second), before);
        }
        self.end_link(first);
        self.end_link(second);
        self.pairs.push(Pair::new(first, second));
        self.windows
            .show_beside(Tab::View(second), Tab::View(first));
    }

    pub fn end_link(&mut self, view: ViewId) {
        self.pairs.retain(|p| !p.has(view));
    }

    /// As a hanging protocol wants it. A comparison that the user has begun stays.
    fn open_previous(&mut self, view: ViewId, study: StudyId) {
        let open = self.views.contains_key(&view.0);
        if !open || self.pair_of(view).is_some() || self.view_of(study).is_some() {
            return;
        }
        let front = self.is_in_front(view);
        if let Some(new) = self.open(study, None) {
            if let Some(view) = self.views.get_mut(&new.0) {
                view.come_with_another();
            }
            self.link(view, new);
            if front {
                self.show(Tab::View(view));
            }
        }
    }

    /// Opens a study to be compared with one that is open.
    pub fn open_beside(&mut self, view: ViewId, study: StudyId) -> Option<ViewId> {
        self.open_series_beside(view, study, None)
    }

    /// The same for a click on another study in the list of the series. A comparison with this
    /// very study goes on, with all that was matched in it.
    fn compare(&mut self, view: ViewId, study: StudyId, series: Option<SeriesId>) {
        let study = match &self.shelf {
            Shelf::Open(library) => library.shown_in(study),
            _ => return,
        };
        let other = self.pair_of(view).map(|p| p.other(view));
        let is_it = |id: &ViewId| self.views.get(&id.0).is_some_and(|v| v.study == study);
        let Some(other) = other.filter(is_it) else {
            self.open_series_beside(view, study, series);
            return;
        };
        if !self.is_in_front(other) {
            self.pair_beside(view);
        }
        if let Some(series) = series {
            self.with_view(other, |v, services| v.show_in_active(series, services));
        }
    }

    fn open_series_beside(
        &mut self,
        view: ViewId,
        study: StudyId,
        series: Option<SeriesId>,
    ) -> Option<ViewId> {
        let new = self.open(study, series)?;
        for id in [view, new] {
            if let Some(view) = self.views.get_mut(&id.0) {
                view.without_previous();
            }
        }
        self.link(view, new);
        for id in [view, new] {
            if let Some(view) = self.views.get_mut(&id.0) {
                view.show_alone();
            }
        }
        Some(new)
    }

    fn pair_beside(&mut self, view: ViewId) {
        let pair = self.pairs.iter().find(|p| p.has(view));
        if let Some([first, second]) = pair.map(|p| p.views.map(Tab::View)) {
            self.dock_tab(first);
            self.dock_tab(second);
            self.windows.show_beside(second, first);
        }
    }

    /// For `--flow`: with its two studies, in the order of the pair.
    pub fn pair_mut(&mut self, view: ViewId) -> Option<(&mut Pair, [&StudyView; 2])> {
        let pair = self.pairs.iter_mut().find(|p| p.has(view))?;
        let [a, b] = pair.views.map(|v| self.views.get(&v.0));
        Some((pair, [a?, b?]))
    }

    pub fn pair_of(&self, view: ViewId) -> Option<&Pair> {
        self.pairs.iter().find(|p| p.has(view))
    }

    /// Opens the tab or brings it to the front.
    fn show(&mut self, tab: Tab) {
        if self.windows.torn_off.contains(&tab) {
            let ctx = self.tasks.bus.ctx();
            ctx.send_viewport_cmd_to(tab.viewport(), ViewportCommand::Focus);
        } else {
            self.windows.show_tab(tab);
        }
    }

    fn close_feature_tab(&mut self, tab: FeatureTab) {
        self.leave_full_screen(Tab::Feature(tab));
        self.windows.remove(Tab::Feature(tab));
        self.features.get_mut(tab.0).tab_closed(tab.1);
    }

    /// Before a tab goes to another window or away.
    fn leave_full_screen(&mut self, tab: Tab) {
        if self.full_screen.is_some_and(|f| f.0 == tab) {
            self.set_full_screen(None);
        }
    }

    pub fn tear_off(&mut self, id: ViewId) {
        self.tear_off_tab(Tab::View(id));
    }

    pub fn dock(&mut self, id: ViewId) {
        self.dock_tab(Tab::View(id));
    }

    fn tear_off_tab(&mut self, tab: Tab) {
        self.leave_full_screen(tab);
        self.windows.tear_off(tab);
    }

    fn dock_tab(&mut self, tab: Tab) {
        self.leave_full_screen(tab);
        self.windows.dock(tab);
    }

    pub fn show_studies(&mut self) {
        self.windows.show_tab(Tab::Studies);
    }

    pub fn set_layout(&mut self, id: ViewId, rows: u32, columns: u32) {
        self.with_view(id, |view, services| {
            view.set_layout(rows, columns, services)
        });
    }

    // State

    /// Whether paths wait to be opened, or are being imported or looked through for that.
    pub fn is_opening(&self) -> bool {
        self.opens || self.opening.is_some() || !self.open_next.is_empty()
    }

    #[cfg(test)]
    pub fn views(&self) -> impl Iterator<Item = &StudyView> {
        self.views.values()
    }

    /// Not behind another tab.
    pub fn is_in_front(&self, view: ViewId) -> bool {
        let tab = Tab::View(view);
        let mut leaves = self.windows.dock.iter_leaves();
        self.windows.torn_off.contains(&tab)
            || leaves.any(|(_, leaf)| leaf.tabs().get(leaf.active.0) == Some(&tab))
    }

    #[cfg(test)]
    pub fn shows_a_study(&self) -> bool {
        self.shows_images()
    }

    pub fn view_of(&self, study: StudyId) -> Option<ViewId> {
        self.views.values().find(|v| v.study == study).map(|v| v.id)
    }

    /// Of the library.
    pub fn folder(&self) -> &std::path::Path {
        &self.folder
    }

    pub fn view(&self, id: ViewId) -> Option<&StudyView> {
        self.views.get(&id.0)
    }

    pub fn view_mut(&mut self, id: ViewId) -> Option<&mut StudyView> {
        self.views.get_mut(&id.0)
    }

    pub fn is_torn_off(&self, id: ViewId) -> bool {
        self.windows.torn_off.contains(&Tab::View(id))
    }

    /// Whether a tab of a feature is open, and if so, whether it has a native window.
    pub fn feature_window(&self, tab: FeatureTab) -> Option<bool> {
        let tab = Tab::Feature(tab);
        let torn_off = self.windows.torn_off.contains(&tab);
        (torn_off || self.windows.dock.find_tab(&tab).is_some()).then_some(torn_off)
    }

    pub fn library_error(&self) -> Option<&str> {
        match &self.shelf {
            Shelf::Failed(e) => Some(e),
            Shelf::NoCopy(why) => Some(why),
            Shelf::Lost(lost) => lost.error(),
            _ => None,
        }
    }

    /// For the steps of `--flow`.
    pub fn gpu(&self) -> Option<&RenderState> {
        self.gpu.as_ref()
    }

    /// So that images are read again when their series is opened again, for the flow.
    pub fn forget_images(&self) {
        self.loader.forget_closed();
    }

    pub fn open_views(&self) -> Vec<ViewId> {
        self.views.keys().copied().map(ViewId).collect()
    }

    pub fn views_settled(&self) -> bool {
        self.restoring.is_none() && self.views.values().all(StudyView::settled)
    }

    pub fn first_own_window(&self) -> Option<ViewId> {
        self.windows.torn_off.iter().find_map(|t| match t {
            Tab::View(id) => Some(*id),
            _ => None,
        })
    }

    /// For the tests and `--flow`.
    pub fn library(&self) -> Option<&Library> {
        match &self.shelf {
            Shelf::Open(library) => Some(library),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn covers_screen(&self, view: ViewId) -> bool {
        self.full_screen.is_some_and(|f| f.0 == Tab::View(view))
    }

    pub fn importing(&self) -> Option<&Importing> {
        self.importing.as_ref()
    }

    #[cfg(test)]
    pub fn send(&self, message: Message) {
        self.tasks.bus.send(message);
    }

    /// The command search is open.
    pub fn searches(&self) -> bool {
        self.search.is_some()
    }

    pub fn library_open(&self) -> bool {
        matches!(self.shelf, Shelf::Open(_))
    }

    pub fn own_windows(&self) -> usize {
        self.windows.torn_off.len()
    }

    /// All small pictures asked for are made.
    pub fn pictures_ready(&self) -> bool {
        self.thumbnails.settled() && self.browser.large_settled() && !self.heroes.is_busy()
    }

    #[cfg(test)]
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    /// Of the main window.
    pub fn width_in_points(&self) -> f32 {
        self.width
    }

    /// Calls `work` when the library and the view are open.
    pub fn with_view(&mut self, id: ViewId, work: impl FnOnce(&mut StudyView, Services)) {
        if let Shelf::Open(library) = &self.shelf
            && let Some(view) = self.views.get_mut(&id.0)
        {
            let services = Services {
                library,
                tasks: &self.tasks,
                loader: &self.loader,
            };
            work(view, services);
        }
    }

    /// Calls `work` when the library is open.
    pub fn with_features<R>(
        &mut self,
        work: impl FnOnce(&mut Features, &mut FeatureContext) -> R,
    ) -> Option<R> {
        self.features_of_tab(None, false, false, work)
    }

    fn features_of_tab<R>(
        &mut self,
        tab: Option<FeatureTab>,
        own_window: bool,
        keys: bool,
        work: impl FnOnce(&mut Features, &mut FeatureContext) -> R,
    ) -> Option<R> {
        let Shelf::Open(library) = &self.shelf else {
            return None;
        };
        let covering = self.full_screen.map(|f| f.0);
        let notes = tab.map(|_| self.notes()).unwrap_or_default();
        let mut cx = FeatureContext {
            notes,
            services: Services {
                library,
                tasks: &self.tasks,
                loader: &self.loader,
            },
            settings: &mut self.settings,
            gpu: self.gpu.as_ref(),
            own_window,
            keys,
            full_screen: tab.is_some_and(|t| covering == Some(Tab::Feature(t))),
        };
        Some(work(&mut self.features, &mut cx))
    }

    /// Decoded images and the pictures of open videos have one limit together.
    fn share_memory(&mut self) {
        let films = films::films().reserved_bytes();
        if films != self.film_bytes {
            self.film_bytes = films;
            let all = LoaderConfig::default().cache_bytes;
            self.loader.set_cache_bytes(all.saturating_sub(films));
        }
    }

    // Work of each frame

    /// Takes over results and starts what is due. Never waits.
    pub fn logic(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.tasks.messages.try_recv() {
            self.receive(message);
        }
        self.take_handed_over();
        self.text_shown = self.settings.share_text(self.text_shown);
        crate::length::use_unit(self.settings.program.length);
        self.databases.logic(&self.tasks);
        self.preferences.logic(&self.settings, &self.tasks);
        self.thumbnails.update(ctx);
        self.share_memory();
        self.close_when_ready(ctx);
        for id in self.views.keys().copied().map(ViewId).collect::<Vec<_>>() {
            let mut left = None;
            self.with_view(id, |view, services| left = view.logic(ctx, services));
            let Some(view) = self.views.get_mut(&id.0) else {
                continue;
            };
            let (asks, stays) = (view.begins_to_ask(), view.stays());
            // It can be a tab from before it was merged.
            let opened = view.study;
            let study = self.shown_as(opened);
            if left == Some(Leaving::Tab) {
                self.close_view(id);
                if self.browser.deletes(study) {
                    // It goes on there, as soon as nothing shows the study.
                    self.show_studies();
                }
            } else if asks {
                self.show(Tab::View(id));
            }
            if stays {
                self.browser.study_stays(study);
            }
        }
        if self.library_open() && self.closing.is_none() && !self.media_next.is_empty() {
            let paths = std::mem::take(&mut self.media_next);
            let (others, paths): (Vec<_>, Vec<_>) = paths
                .into_iter()
                .partition(|p| crate::browser::formats::is_other_format(p));
            if !others.is_empty() {
                self.show_studies();
                self.browser.open_formats(others);
            }
            if !paths.is_empty() {
                self.request(feature::Request::To(Kind::Media, Command::ReadMedia(paths)));
            }
        }
        let views = &self.views;
        let rois = |study| {
            let view = views.values().find(|v| v.study == study);
            view.map(StudyView::rois)
        };
        let settings = &self.settings.viewer.rois;
        self.features.print.look_at_rois(rois, settings);
        self.features.movie.look_at_rois(rois, settings);
        self.features.volume3d.look_at_rois(rois);
        let front = |id: ViewId| views.get(&id.0).and_then(StudyView::front);
        self.features.meta_data.follow(front);
        // Lent out, because it works with the views.
        let mut plugins = std::mem::take(&mut self.features.plugins);
        for id in plugins.views() {
            self.with_view(id, |view, services| plugins.with_view(view, services));
            if self.view(id).is_none() {
                plugins.view_gone(id);
            }
        }
        self.features.plugins = plugins;
        self.with_features(|features, cx| {
            features.cpr.know(&features.mpr);
            features.volume3d.know(&mut features.mpr);
            for kind in Kind::ALL {
                features.get_mut(*kind).logic(cx);
            }
        });
        match self.features.movie.copied.take() {
            Some(Ok(copied)) => {
                // What was said about the former one is not true for long.
                (self.notice, self.trouble) = (None, None);
                self.handout.copy(copied);
            }
            Some(Err(why)) => (self.notice, self.trouble) = (None, Some(why)),
            None => {}
        }
        match self.handout.logic(&self.tasks) {
            Some(Ok(text)) => (self.notice, self.trouble) = (Some(text), None),
            Some(Err(why)) => (self.notice, self.trouble) = (None, Some(why)),
            None => {}
        }
        if let Shelf::Open(library) = &self.shelf
            && self.closing.is_none()
        {
            self.backups.logic(library, &self.tasks);
            self.completion.logic(library, &self.tasks);
        }
        if !self.library_open() {
            return;
        }
        // Something was chosen while everything ends. It must not begin then.
        let paths = match self.closing {
            None => self.next_import(),
            Some(_) => None,
        };
        let Shelf::Open(library) = &self.shelf else {
            return;
        };
        if let Some(paths) = paths {
            match Importing::start(library, paths, &self.tasks) {
                Ok(importing) => self.importing = Some(importing),
                Err(e) => {
                    self.opening = None;
                    self.trouble = Some(format!("The import could not start: {e}"));
                }
            }
        }
        if self.importing.as_mut().is_some_and(Importing::follow) {
            self.browser.refresh();
        }
        if !self.browser.page_was_seen() {
            self.heroes.rest();
        }
        self.browser.next_frame();
        self.browser.update(Services {
            library,
            tasks: &self.tasks,
            loader: &self.loader,
        });
    }

    fn use_library(&mut self, library: Library) {
        self.settings = Settings::load(library.root());
        // It is one list for the whole process, and the tests run beside each other.
        if !cfg!(test) || self.settings.viewer.own != viewer_engine::Own::default() {
            self.settings.viewer.own.install();
        }
        self.text_shown = self.settings.viewer.annotations;
        self.settings.mpr.text = self.text_shown;
        crate::keys::use_settings(&self.settings.keys);
        self.use_memory_setting();
        self.browser.use_settings(&self.settings.browser);
        self.thumbnails.set_library(library.clone());
        self.heroes.forget();
        library.set_comment_rule(self.settings.browser.comments.rule());
        // Made or fetched before the program ended.
        self.import(crate::browser::incoming::left_over(library.root()));
        static OPENED: AtomicU64 = AtomicU64::new(1);
        self.opened = OPENED.fetch_add(1, Ordering::Relaxed);
        self.merged.clear();
        self.merges_asked = 0;
        self.shelf = Shelf::Open(library);
        self.with_features(|features, cx| {
            for kind in Kind::ALL {
                features.get_mut(*kind).start(cx);
            }
        });
        if let Some(session) = self.restoring.take() {
            self.restore(session);
        }
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Library(Ok(library)) if library.loss().is_some() => {
                self.shelf = Shelf::Lost(Lost::new(library));
            }
            Message::Rebuilt(result) => {
                match result {
                    Ok(done) => self.notice = Some(lost::outcome(&done)),
                    Err(e) => self.trouble = Some(format!("The database was not made: {e}")),
                }
                self.open_library();
            }
            Message::Library(Ok(library)) => {
                if let Some(done) = library.upgraded() {
                    self.copy_notice = Some(lost::upgraded(done));
                }
                self.use_library(library);
            }
            Message::NoCopy(why) => self.shelf = Shelf::NoCopy(why),
            Message::Library(Err(e)) => self.shelf = Shelf::Failed(e),
            Message::Browser(answer) => self.browser.receive(answer),
            Message::View(id, answer) => {
                self.with_view(id, |view, services| view.receive(answer, services));
            }
            Message::Shown(answer) => self.shown_now(answer),
            Message::Request(request) => self.request(request),
            Message::Import(event) => {
                if let ImportEvent::Imported(images) = &event {
                    let studies: BTreeSet<i64> = images.iter().map(|i| i.1.0).collect();
                    let studies: Vec<StudyId> = studies.into_iter().map(StudyId).collect();
                    self.with_features(|features, cx| {
                        for kind in Kind::ALL {
                            features.get_mut(*kind).imported(&studies, cx);
                        }
                    });
                }
                let summary = self.importing.as_mut().and_then(|i| i.event(event));
                if let Some(summary) = summary
                    && let Some(importing) = self.importing.take()
                {
                    let studies = summary.studies.clone();
                    let (made, given_up) = (importing.made.clone(), importing.given_up);
                    let report = importing.into_report(summary);
                    let done = crate::browser::incoming::done(made, &report, given_up);
                    self.forget_made(done);
                    match self.opening.take() {
                        Some(paths) if report.summary.stopped.is_none() => {
                            self.imported_to_open(paths, report);
                        }
                        _ => self.add_report(report),
                    }
                    self.browser.refresh();
                    self.tell_views(News::Arrived, studies);
                }
            }
            Message::Opened(study, report) => {
                self.opens = false;
                match study.filter(|_| self.closing.is_none()) {
                    // Nothing to read when all went well.
                    Some(study) => {
                        self.open(study, None);
                        if has_problems(&report) || report.summary.not_dicom > 0 {
                            self.add_report(report);
                        }
                    }
                    None => {
                        self.set_full_screen(None);
                        self.show_studies();
                        self.add_report(report);
                    }
                }
            }
            Message::OtherPatient(id, next, found) => self.other_patient(id, next, found),
            Message::Marked(marked, within, found) => self.marked_found(marked, within, found),
            Message::Picked(paths) => {
                self.picking = false;
                self.import_chosen(paths);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        self.width = ui.max_rect().width();
        self.window = ui.input(|i| open_window(i.viewport()));
        let shown = self.windows.focused();
        if let Some(Tab::View(id)) = shown {
            self.last_view = Some(id);
        }
        self.guide_logic(ui.ctx());
        self.take_dropped_files(ui.ctx(), shown);
        // What covers the screen is alone there.
        let covered = self.full_screen.map(|f| f.0);
        let covered = covered.filter(|t| !self.windows.torn_off.contains(t));
        self.menu_bar(ui, covered.or(shown), false, covered.is_some());
        // Studies say themselves what has to be visible, and have the window for the images.
        let quiet = self.only_studies_in_front() || self.only_patients_in_front();
        if !quiet || self.has_to_tell() {
            egui::Panel::bottom("status")
                .frame(theme::bar(false))
                .show_separator_line(true)
                .show(ui, |ui| self.status_bar(ui));
        }
        self.with_features(|features, cx| features.control.ask_ui(ui, cx));
        if self.copy_notice.is_some() {
            egui::Panel::bottom("copy-notice")
                .frame(theme::bar(false))
                .show_separator_line(true)
                .show(ui, |ui| self.copy_notice_ui(ui));
        }
        let above = ui.available_height();
        self.guide_card(ui, ViewportId::ROOT);
        let card = above - ui.available_height();
        let show_report = self.report.is_some() && (self.show_report || !self.shows_images());
        if show_report && self.shows_images() {
            // The window with the report lies here, and not over an image.
            let height = report_rect(ui.ctx());
            let height = height.map_or(REPORT_HEIGHT, |r| r.height());
            egui::Panel::bottom("import-report-room")
                .exact_size(height + 16.0)
                .show_separator_line(true)
                .show(ui, |_| {});
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.main_window(ui));
        self.torn_off_windows(ui.ctx());
        self.follow_full_screen(ui.ctx());
        for view in self.views.values_mut() {
            view.end_frame();
        }
        if show_report
            && let Some(report) = &mut self.report
            && let Some(wish) = report.ui(ui.ctx(), card)
        {
            self.close_report();
            if let browser::Wish::Form(paths) = wish {
                self.set_full_screen(None);
                self.show_studies();
                self.browser.open_formats(paths);
            }
        }
        self.drop_hint(ui.ctx());
        if self.library_open() && self.closing.is_none() {
            let (settings, tasks) = (&self.settings, &self.tasks);
            match self.preferences.ui(ui.ctx(), settings, tasks) {
                Some(preferences::Wish::Use(new)) => self.change_settings(*new),
                Some(preferences::Wish::Save) => self.save_settings(),
                Some(preferences::Wish::Go(page)) => self.show_page(page),
                None => {}
            }
        }
        if self.databases.is_shown() && self.closing.is_none() {
            let ends = self.ends();
            let (settings, tasks) = (&self.settings, &self.tasks);
            let next = self.databases.ui(ui.ctx(), &ends, settings, tasks);
            if let Some(next) = next {
                self.leave_for(next);
            }
        }
        self.guide_end(ui.ctx());
    }

    /// The main window has nothing but images of studies, without a list or another tab.
    fn only_studies_in_front(&self) -> bool {
        if !self.library_open() || self.closing.is_some() {
            return false;
        }
        let covering = self.full_screen.map(|f| f.0);
        if let Some(tab) = covering.filter(|t| !self.windows.torn_off.contains(t)) {
            return has_own_notes(tab);
        }
        let fronts = self.windows.fronts();
        !fronts.is_empty() && fronts.into_iter().all(has_own_notes)
    }

    /// The page of a patient, which says itself that it is not for diagnostic use.
    fn only_patients_in_front(&self) -> bool {
        self.library_open()
            && self.closing.is_none()
            && self.full_screen.is_none()
            && self.settings.browser.view == crate::browser::View::Patients
            && self.windows.fronts().iter().all(|t| *t == Tab::Studies)
    }

    /// The status bar has more than the notes that are always there.
    fn has_to_tell(&self) -> bool {
        let report = self.report.is_some() && !self.show_report;
        let features = Kind::ALL.iter();
        // A study shows its notes itself.
        let notes = self.only_patients_in_front() && self.notes().len() > 1;
        notes
            || self.trouble.is_some()
            || self.notice.is_some()
            || self.importing.is_some()
            || report
            || self.report.is_none() && self.closed_report.is_some()
            || features
                .into_iter()
                .any(|k| self.features.get(*k).has_status())
    }

    /// Whether the main window shows anything but the study list. Nothing may lie over that.
    fn shows_images(&self) -> bool {
        let covering = self.full_screen.map(|f| f.0);
        let covering = covering.filter(|t| !self.windows.torn_off.contains(t));
        let fronts = self.windows.fronts();
        covering.is_some() || fronts.iter().any(|t| *t != Tab::Studies)
    }

    fn close_report(&mut self) {
        let closed = std::mem::replace(&mut self.report, self.later_reports.pop_front());
        if let Some(closed) = closed.filter(has_problems) {
            self.closed_report = Some(closed);
        }
        self.show_report = false;
    }

    /// The way to a report that is not on the screen.
    fn report_button(&mut self, ui: &mut Ui) {
        let hidden = self.report.as_ref().filter(|_| !self.show_report);
        if let Some(report) = hidden {
            if self.shows_images() && ui.button(report.title()).clicked() {
                self.show_report = true;
            }
        } else if self.report.is_none()
            && self.closed_report.is_some()
            && ui.button("Import problems").clicked()
        {
            self.report = self.closed_report.take();
            self.show_report = true;
        }
    }

    fn main_window(&mut self, ui: &mut Ui) {
        match &mut self.shelf {
            Shelf::Open(_) => {}
            Shelf::Lost(lost) => {
                match lost.ui(ui, &self.folder, &self.tasks) {
                    Some(lost::Choice::Look(library)) => self.use_library(library),
                    Some(lost::Choice::Again) => self.open_library(),
                    None => {}
                }
                return;
            }
            Shelf::NoCopy(why) => {
                match lost::no_copy(ui, why) {
                    Some(true) => self.open_library_with(Library::open_without_copy),
                    Some(false) => self.open_library(),
                    None => {}
                }
                return;
            }
            Shelf::Opening => {
                theme::notice(ui, ui.max_rect(), "Opening the library", "", theme::DIM);
                return;
            }
            Shelf::Failed(reason) => {
                let title = "The library cannot be opened";
                let rect = ui.max_rect();
                theme::notice(ui, rect, title, reason, theme::ERROR);
                let button = egui::Rect::from_center_size(
                    rect.center() + egui::vec2(0.0, 48.0),
                    egui::vec2(90.0, theme::CONTROL),
                );
                let others = button.translate(egui::vec2(0.0, 34.0));
                let others = others.expand2(egui::vec2(40.0, 0.0));
                if ui.put(button, egui::Button::new("Try again")).clicked() {
                    self.open_library();
                } else if ui
                    .put(others, egui::Button::new("Other databases\u{2026}"))
                    .clicked()
                {
                    self.databases.show();
                }
                return;
            }
        }
        if self.closing.is_some() {
            let what = self.busy().join(", ");
            let title = match &self.next {
                Some(_) => "Closing this database",
                None => "Closing",
            };
            theme::notice(ui, ui.max_rect(), title, &what, theme::DIM);
            // Its tab is not drawn any more. A window of its own still is.
            let mut views = self.views.values().filter(|v| v.asks()).map(|v| v.id);
            let asks = views.find(|id| !self.windows.torn_off.contains(&Tab::View(*id)));
            if let Some(id) = asks {
                self.with_view(id, |v, services| v.leaving_questions(ui, services));
            }
            return;
        }
        let covering = self.full_screen.map(|f| f.0);
        if let Some(tab) = covering.filter(|t| !self.windows.torn_off.contains(t)) {
            for (id, request) in self.draw_tab(ui, tab, false, true) {
                self.view_request(id, request);
            }
            return;
        }
        let keys = self.windows.focused();
        let mut requests = Vec::new();
        let mut views = Vec::new();
        let mut closed = Vec::new();
        let no_strip = self.windows.needs_no_strip();
        for (_, leaf) in self.windows.dock.iter_leaves_mut() {
            leaf.tab_bar_hidden = no_strip;
        }
        self.several_fronts = self.windows.fronts().len() > 1;
        self.stage = match self.windows.fronts()[..] {
            [Tab::View(a), Tab::View(b)] if self.pairs.iter().any(|p| p.has(a) && p.has(b)) => {
                let leads = if keys == Some(Tab::View(b)) { b } else { a };
                Some((ui.max_rect(), leads))
            }
            _ => None,
        };
        let names = self.tab_names(ui);
        let mut dock = std::mem::replace(&mut self.windows.dock, DockState::new(Vec::new()));
        dock.translations.accessibility.add_button = tabs::ALL_TABS.into();
        let fronts = names.too_many.then(|| dock.clone());
        let style = theme::dock_style(ui);
        DockArea::new(&mut dock)
            .style(style)
            .hidable_tab_bars(no_strip)
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_add_buttons(names.too_many)
            .show_add_popup(names.too_many)
            .show_inside(
                ui,
                &mut Tabs {
                    app: self,
                    keys,
                    requests: &mut requests,
                    views: &mut views,
                    closed: &mut closed,
                    names: &names,
                    fronts: fronts.as_ref(),
                },
            );
        if names.too_many && !no_strip {
            tabs::mark_lists(ui, &dock);
        }
        self.windows.dock = dock;
        self.windows.adopt_floating();
        if let Some(tab) = self.wanted_tab.take() {
            self.show(tab);
            ui.ctx().request_repaint();
        }
        for (id, request) in views {
            self.view_request(id, request);
        }
        for tab in closed {
            self.close_feature_tab(tab);
        }
        for request in requests {
            self.browser_request(request);
        }
    }

    /// The only place that makes native windows. They are drawn within the pass of the main
    /// window: on Windows, windows that draw on their own freeze the main one.
    fn torn_off_windows(&mut self, ctx: &egui::Context) {
        let tabs = self.windows.torn_off.clone();
        self.shown_windows.retain(|t| tabs.contains(t));
        for (n, tab) in tabs.into_iter().enumerate() {
            let step = 32.0 * n as f32;
            // Window titles are visible to other programs, so they name nobody.
            let title = match tab {
                Tab::View(id) => format!("Viewer - study {}", id.0),
                Tab::Feature(FeatureTab(kind, number)) => {
                    format!("Viewer - {} {number}", self.features.get(kind).name())
                }
                Tab::Studies => continue,
            };
            let before = self.windows.sizes.iter().find(|s| s.0 == tab);
            let before = before.map(|s| s.1).unwrap_or_default();
            let builder = ViewportBuilder::default()
                .with_title(title)
                .with_inner_size(before.size().unwrap_or([820.0 - step, 700.0 - step]))
                .with_maximized(before.maximised)
                .with_min_inner_size([420.0, 320.0]);
            let started = Instant::now();
            let requests = ctx.show_viewport_immediate(tab.viewport(), builder, |ui, _| {
                // egui makes the window before it asks what is in it.
                if !self.shown_windows.contains(&tab) {
                    self.shown_windows.push(tab);
                    desktop::prepare_new_windows();
                    self.windows_made
                        .push(started.elapsed().as_secs_f64() * 1e3);
                }
                let mut requests = Vec::new();
                self.take_dropped_files(ui.ctx(), Some(tab));
                let covered = self.full_screen.is_some_and(|f| f.0 == tab);
                self.menu_bar(ui, Some(tab), true, covered);
                if !has_own_notes(tab) {
                    egui::Panel::bottom("window-status")
                        .frame(theme::bar(true))
                        .show_separator_line(true)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| self.standing_notes(ui));
                        });
                }
                self.guide_card(ui, tab.viewport());
                egui::CentralPanel::no_frame().show(ui, |ui| {
                    requests = self.draw_tab(ui, tab, true, true);
                });
                // Closing the window loses nothing: the study returns to the main window.
                if ui.input(|i| i.viewport().close_requested()) {
                    self.dock_tab(tab);
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
                guide::ring(ui.ctx());
                self.drop_hint(ui.ctx());
                requests
            });
            self.window_passes += 1;
            for (id, request) in requests {
                self.view_request(id, request);
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
    }

    fn draw_tab(
        &mut self,
        ui: &mut Ui,
        tab: Tab,
        own_window: bool,
        keys: bool,
    ) -> Vec<(ViewId, ViewRequest)> {
        crate::keys::drawing(menu::scope(Some(tab)), || match tab {
            Tab::Studies => Vec::new(),
            Tab::View(id) => {
                let requests =
                    self.with_drawn_view(id, own_window, keys, |view, cx| view.ui(ui, cx));
                self.with_features(|features, cx| features.plugins.float(ui, id, cx));
                requests.into_iter().map(|r| (id, r)).collect()
            }
            Tab::Feature(tab) => {
                self.features_of_tab(Some(tab), own_window, keys, |features, cx| {
                    features.get_mut(tab.0).ui(tab.1, ui, cx);
                });
                Vec::new()
            }
        })
    }

    /// The same for the study list. Does nothing while no library is open.
    fn with_browser(
        &mut self,
        keys: bool,
        work: impl FnOnce(&mut Browser, &mut BrowserContext),
    ) -> Vec<Request> {
        let Shelf::Open(library) = &self.shelf else {
            return Vec::new();
        };
        let importing = self.importing.as_ref().map(Importing::activity);
        let features = Kind::ALL.iter();
        let features = features.flat_map(|k| self.features.get(*k).activity());
        let activity: Vec<_> = (importing.into_iter())
            .chain(self.browser.activities())
            .chain(features)
            .collect();
        // Windows with images that can be seen beside the list.
        let beside = self.windows.dock.main_surface().iter();
        let beside = beside.filter(|n| n.is_leaf()).count() > 1;
        let quiet = activity.is_empty() && !beside && self.windows.torn_off.is_empty();
        let chosen = &self.settings.pacs.on_demand;
        let row = self.browser.page_row();
        self.features.pacs.look_at(row, chosen);
        let open = self.views.values().map(|v| v.study);
        let mut open_studies: Vec<StudyId> = open.flat_map(|s| [s, self.shown_as(s)]).collect();
        open_studies.dedup();
        let mut cx = BrowserContext {
            services: Services {
                library,
                tasks: &self.tasks,
                loader: &self.loader,
            },
            thumbnails: &mut self.thumbnails,
            heroes: &mut self.heroes,
            quiet,
            settings: &mut self.settings.browser,
            reports: &mut self.features.report.states,
            viewer: &self.settings.viewer,
            gfx: self.gfx.as_ref(),
            library_name: self.databases.name(),
            databases: self.databases.others(),
            sources: self.features.pacs.sources(),
            activity,
            distant: self.features.pacs.distant(),
            importing: self.importing.as_ref(),
            open_studies,
            merges_asked: self.merges_asked > 0,
            keys,
            requests: Vec::new(),
        };
        work(&mut self.browser, &mut cx);
        cx.requests
    }

    /// Lends the view what it needs to be drawn, or to do what a menu says.
    fn with_drawn_view(
        &mut self,
        id: ViewId,
        own_window: bool,
        keys: bool,
        work: impl FnOnce(&mut StudyView, &mut ViewContext),
    ) -> Vec<ViewRequest> {
        let Shelf::Open(library) = &self.shelf else {
            return Vec::new();
        };
        let full_screen = self.full_screen.is_some_and(|f| f.0 == Tab::View(id));
        let notes = self.notes();
        // While it is drawn, it can look at the one it is compared with.
        let Some(mut view) = self.views.remove(&id.0) else {
            return Vec::new();
        };
        let mut pair = self.pairs.iter_mut().find(|p| p.has(id));
        let other = pair.as_ref().map(|p| p.other(id).0);
        let partner = pair.as_mut().and_then(|pair| {
            let other = self.views.get(&pair.other(id).0)?;
            Some(Partner::new(pair, &view, other))
        });
        let is_with = |v: &&StudyView| Some(v.id.0) == other || v.is_same_patient(&view);
        let newer = |v: &&StudyView| v.is_newer_than(&view);
        let place = self.views.values().filter(&is_with).filter(newer).count();
        // The colours that the other ones have on their images.
        let open = self.views.values().filter(is_with).map(|v| {
            let with = |o: &&StudyView| o.id != v.id && o.is_same_patient(v);
            let newer = |o: &&StudyView| o.is_newer_than(v);
            let others = self.views.values().filter(with).filter(newer).count();
            (v.study, others + usize::from(view.is_newer_than(v)))
        });
        let open = open.collect();
        let stage = self
            .stage
            .filter(|_| partner.is_some() && !own_window && !full_screen);
        let shown = view.active().map(|c| c.row.id);
        let loaded = shown.and_then(|id| {
            let all = self.features.mpr.loaded();
            let found = all.into_iter().find(|l| l.series == id);
            found.map(|l| (id, l.volume))
        });
        let mut cx = ViewContext {
            loaded,
            beside: self.several_fronts && !own_window && !full_screen,
            stage: stage.map(|s| s.0),
            leads: stage.is_none_or(|s| s.1 == id),
            place,
            open,
            library_changes: self.browser.library_changes(),
            notes,
            gfx: self.gfx.as_ref(),
            services: Services {
                library,
                tasks: &self.tasks,
                loader: &self.loader,
            },
            thumbnails: &mut self.thumbnails,
            settings: &mut self.settings.viewer,
            own_window,
            keys,
            full_screen,
            pair: partner,
            others: self.views.values().map(|v| (v.id, v.title())).collect(),
            plugins: self.features.plugins.offers(),
            requests: Vec::new(),
        };
        work(&mut view, &mut cx);
        let requests = cx.requests;
        let other = other.and_then(|id| self.views.get_mut(&id));
        if view.pair_drawn(pair, other) {
            self.tasks.bus.ctx().request_repaint_of(ViewportId::ROOT);
        }
        self.views.insert(id.0, view);
        requests
    }

    pub fn view_request(&mut self, id: ViewId, request: ViewRequest) {
        match request {
            ViewRequest::TearOff => self.tear_off(id),
            ViewRequest::Dock => self.dock(id),
            ViewRequest::Close => {
                // Otherwise it closes when its ROIs are saved, or stays with a question.
                if self
                    .views
                    .get_mut(&id.0)
                    .is_none_or(|v| v.leave(Leaving::Tab))
                {
                    self.close_view(id);
                }
            }
            ViewRequest::LibraryChanged => self.browser.refresh(),
            ViewRequest::Copy => self.copy_image(id, false),
            ViewRequest::SaveSettings => self.save_settings(),
            ViewRequest::Search => self.search_from(id),
            ViewRequest::MenuBar => self.toggle_menu_bar(self.window_of(Tab::View(id))),
            ViewRequest::FullScreen(on) => {
                self.set_full_screen(on.then_some(Tab::View(id)));
            }
            ViewRequest::Database => self.list_in_front(),
            ViewRequest::OtherPatient(next) => {
                let study = self.views.get(&id.0).map(|v| v.study);
                if let (Some(study), Shelf::Open(library)) = (study, &self.shelf) {
                    let (library, mut query) = (library.clone(), self.browser.whole_query());
                    // The one that is open may not be the latest of its patient.
                    query.one_of_each_patient = false;
                    self.tasks.query(move |bus| {
                        let found = library.other_patient(&query, study, next);
                        let found = found.map_err(|e| e.to_string());
                        bus.send(Message::OtherPatient(id, next, found));
                    });
                }
            }
            ViewRequest::OpenBeside(study) => self.compare(id, study, None),
            ViewRequest::SeriesBeside(study, series) => self.compare(id, study, Some(series)),
            ViewRequest::Link(other) => self.link(id, other),
            ViewRequest::Beside => self.pair_beside(id),
            ViewRequest::EndLink => self.end_link(id),
        }
    }

    pub fn request(&mut self, request: feature::Request) {
        use feature::Request as R;
        if self.refuses(&request) {
            return;
        }
        if let R::To(_, command) = &request
            && self.views.values().any(|v| v.changes_before(command))
        {
            self.notice = Some(crate::viewer::ORIGINALS.into());
        }
        match request {
            R::OpenStudy(study, series) => {
                self.open(study, series);
            }
            R::OpenImage(study, series, place) => {
                if let Some(id) = self.open(study, None)
                    && let Some(view) = self.views.get_mut(&id.0)
                {
                    view.show_image_soon(series, place);
                }
            }
            R::ShowPoint(series, at) => {
                let linked = self.settings.viewer.sync_position;
                for view in self.views.values_mut() {
                    view.go_to_point(series, at, linked);
                }
            }
            R::LibraryChanged => self.browser.refresh(),
            R::Import(paths) => self.import(paths),
            R::StudyChanged(study) => self.studies_changed(vec![study]),
            R::StudiesArrived => {
                let views: Vec<ViewId> = self.views.values().map(|v| v.id).collect();
                for view in views {
                    self.with_view(view, StudyView::follow_arrivals);
                }
            }
            R::ImagesArrived(study) => self.tell_views(News::Arrived, vec![study]),
            R::SaveSettings => self.save_settings(),
            R::ShowStudies => self.list_in_front(),
            R::ShowOnly(studies) => {
                self.browser.show_only(studies);
                self.list_in_front();
            }
            R::Notice(text) => self.notice = Some(text),
            R::Trouble(text) => self.trouble = Some(text),
            R::Show(tab) => {
                // It would stay behind the one that covers the screen.
                if self.full_screen.is_some_and(|f| f.0 != Tab::Feature(tab)) {
                    self.set_full_screen(None);
                }
                self.show(Tab::Feature(tab));
            }
            R::Close(tab) => self.close_feature_tab(tab),
            R::TearOff(tab) => self.tear_off_tab(Tab::Feature(tab)),
            R::Dock(tab) => self.dock_tab(Tab::Feature(tab)),
            R::FullScreen(tab, on) => self.set_full_screen(on.then_some(Tab::Feature(tab))),
            R::DeviceLost => self.device_lost = true,
            R::OpenPrevious(view, study) => self.open_previous(view, study),
            R::OpenWorkspace(opened) => self.open_workspace(*opened),
            R::To(kind, command) => {
                let inner = match &command {
                    Command::ForMail(inner) => inner,
                    command => command,
                };
                if let Command::Print { study, .. }
                | Command::Movie { study, .. }
                | Command::Images { study, .. }
                | Command::Capture { study, .. }
                | Command::Copy { study, .. } = inner
                {
                    // As they are now, not as they were saved last.
                    let view = self.views.values().find(|v| v.study == *study);
                    let settings = &self.settings.viewer.rois;
                    let rois = view.and_then(|v| v.rois().for_paper(settings));
                    match kind {
                        Kind::Movie => self.features.movie.rois = rois,
                        _ => self.features.print.rois = rois,
                    }
                }
                self.with_features(|features, cx| features.get_mut(kind).command(command, cx));
            }
        }
    }

    fn studies_changed(&mut self, studies: Vec<StudyId>) {
        self.with_features(|features, cx| features.plugins.images_changed(&studies, cx.services));
        self.tell_views(News::Changed, studies);
    }

    /// The open views of these studies show what is new. Those that were opened before their
    /// study was merged into one of them are found in the background: an import can bring
    /// thousands, and the window goes on meanwhile.
    fn tell_views(&mut self, news: News, studies: Vec<StudyId>) {
        let Shelf::Open(library) = &self.shelf else {
            return;
        };
        if self.views.is_empty() && self.merges_asked == 0 {
            // It may be taken apart before one of them is opened again.
            self.merged.clear();
            return;
        }
        if studies.is_empty() {
            return;
        }
        let library = library.clone();
        let open: Vec<(ViewId, StudyId)> = self.views.values().map(|v| (v.id, v.study)).collect();
        let named: HashSet<StudyId> = studies.iter().copied().collect();
        let (these, others): (Vec<_>, Vec<_>) = open.iter().partition(|v| named.contains(&v.1));
        for (view, _) in these {
            self.with_view(view, news.work());
        }
        if news == News::Changed {
            self.merges_asked += 1;
        } else if others.is_empty() {
            return;
        }
        let opened = self.opened;
        self.tasks.query(move |bus| {
            let shown: HashSet<StudyId> = studies.iter().map(|s| library.shown_in(*s)).collect();
            let views = others.into_iter().filter(|v| shown.contains(&v.1));
            bus.send(Message::Shown(Shown {
                opened,
                news,
                views: views.map(|v| v.0).collect(),
                merged: open.iter().map(|v| (v.1, library.shown_in(v.1))).collect(),
            }));
        });
    }

    fn shown_now(&mut self, answer: Shown) {
        // The numbers of studies and views mean others in another library.
        if answer.opened != self.opened {
            return;
        }
        if answer.news == News::Changed {
            self.merges_asked = self.merges_asked.saturating_sub(1);
        }
        self.merged = answer.merged;
        for view in answer.views {
            self.with_view(view, answer.news.work());
        }
    }

    /// The study that an open one is shown in: another one when it was merged after it was
    /// opened.
    fn shown_as(&self, study: StudyId) -> StudyId {
        self.merged.get(&study).copied().unwrap_or(study)
    }

    /// From the menus. The window with the settings is drawn above the main window.
    fn show_settings(&mut self, own_window: bool) {
        self.preferences.show();
        if own_window {
            let ctx = self.tasks.bus.ctx();
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
    }

    fn show_page(&mut self, page: preferences::Page) {
        use crate::{arrange, control, pacs, web};
        use preferences::Page;
        let show = |kind, tab| feature::Request::Show(FeatureTab(kind, tab));
        let request = match page {
            Page::Databases if self.keeps_library() => return,
            Page::Databases => return self.databases.show(),
            Page::Plugins => feature::Request::To(Kind::Plugins, Command::Open),
            Page::Keys => show(Kind::Arrange, arrange::KEYS),
            Page::Protocols => show(Kind::Arrange, arrange::PROTOCOLS),
            Page::Nodes => show(Kind::Pacs, pacs::SETTINGS),
            Page::Rules => show(Kind::Pacs, pacs::RULES),
            Page::FilmPrinters => show(Kind::Print, crate::print::PRINTERS),
            Page::Auto => show(Kind::Pacs, pacs::AUTO),
            Page::Shared => show(Kind::Pacs, pacs::SHARED),
            Page::Web => show(Kind::Web, web::TAB),
            Page::Control => show(Kind::Control, control::TAB),
        };
        self.request(request);
    }

    /// As with the buttons of the window with the settings, for the tests and `--flow`.
    pub fn load_settings(&mut self, file: PathBuf) {
        self.preferences
            .load_from(file, &self.settings, &self.tasks);
    }

    pub fn save_settings_to(&mut self, file: PathBuf) {
        self.preferences.save_to(file, &self.settings, &self.tasks);
    }

    /// As when the user agrees to what the window with the settings asks.
    pub fn agree_to_settings(&mut self) {
        if let Some(preferences::Wish::Use(new)) = self.preferences.agree(&self.settings) {
            self.change_settings(*new);
        }
    }

    pub fn ask_to_reset(&mut self) {
        self.preferences.ask_reset(&self.settings);
    }

    /// Uses other settings from now on. They are not saved yet.
    pub fn change_settings(&mut self, new: Settings) {
        let old = std::mem::replace(&mut self.settings, new);
        let new = &mut self.settings;
        if new.viewer.own != old.viewer.own {
            new.viewer.own.install();
        }
        // Whichever of the two was changed, as from the menus.
        self.text_shown = new.share_text(self.text_shown);
        if new.keys != old.keys {
            crate::keys::use_settings(&new.keys);
        }
        let list = |s: &Settings| {
            let s = &s.browser;
            (s.view, s.sort, s.descending, s.album_orders.clone())
        };
        if list(new) != list(&old) {
            self.browser.use_settings(&self.settings.browser);
        }
        if self.settings.browser.comments != old.browser.comments
            && let Some(library) = self.library()
        {
            library.set_comment_rule(self.settings.browser.comments.rule());
        }
        if self.settings.program != old.program {
            self.use_memory_setting();
        }
    }

    fn save_settings(&mut self) {
        self.text_shown = self.settings.share_text(self.text_shown);
        let (settings, folder) = (self.settings.clone(), self.folder.clone());
        // Not worth a message: the setting works until the end of the program.
        self.tasks.query(move |_| drop(settings.save(&folder)));
    }

    fn set_full_screen(&mut self, tab: Option<Tab>) {
        if self.full_screen.map(|f| f.0) == tab {
            return;
        }
        if let Some((old, _)) = self.full_screen.take() {
            self.cover_screen(old, false);
        }
        let is_open =
            |t: &Tab| self.windows.torn_off.contains(t) || self.windows.dock.find_tab(t).is_some();
        if let Some(tab) = tab.filter(is_open) {
            self.full_screen = Some((tab, false));
            self.cover_screen(tab, true);
        }
    }

    fn window_of(&self, tab: Tab) -> ViewportId {
        if self.windows.torn_off.contains(&tab) {
            tab.viewport()
        } else {
            ViewportId::ROOT
        }
    }

    fn cover_screen(&self, tab: Tab, on: bool) {
        let window = self.window_of(tab);
        let ctx = self.tasks.bus.ctx();
        ctx.send_viewport_cmd_to(window, ViewportCommand::Fullscreen(on));
    }

    /// The user can also leave the full screen with the means of the system.
    fn follow_full_screen(&mut self, ctx: &egui::Context) {
        let Some((tab, done)) = self.full_screen else {
            return;
        };
        let window = self.window_of(tab);
        let covers = ctx.input_for(window, |i| i.viewport().fullscreen);
        match covers {
            Some(true) => self.full_screen = Some((tab, true)),
            Some(false) if done => self.full_screen = None,
            _ => {}
        }
    }

    pub fn browser_request(&mut self, request: Request) {
        match request {
            Request::Tour => self.begin_tour(None),
            Request::PickFolder => self.pick(self.folder_dialog),
            Request::Import(folder) => self.import(vec![folder]),
            Request::PickFiles => self.pick(self.files_dialog),
            Request::Databases(_) if self.keeps_library() => {}
            Request::Databases(None) => self.databases.show(),
            Request::Settings => self.preferences.show(),
            Request::Databases(Some(folder)) => self.databases.open(folder, None, &self.tasks),
            Request::ShowViewers => self.show_viewers(),
            Request::ShowMenu => self.toggle_menu_bar(ViewportId::ROOT),
            Request::CancelImport => self.give_up_import(),
            Request::Open { study, series } => {
                self.open(study, series);
            }
            Request::Compare(study, earlier) => {
                if let Some(view) = self.open(study, None) {
                    self.open_beside(view, earlier);
                }
            }
            Request::OpenMarked(marked, studies, within) => {
                self.open_marked(marked, studies, within);
            }
            Request::CloseStudies(studies) => {
                // Also one that was opened before it was merged into one of them.
                let is_one = |s| studies.contains(&s) || studies.contains(&self.shown_as(s));
                let views = self.views.values().filter(|v| is_one(v.study));
                let views: Vec<ViewId> = views.map(|v| v.id).collect();
                for view in views {
                    // It asks first, and closes by itself unless the user wants to stay.
                    let v = self.views.get(&view.0);
                    if v.is_some_and(StudyView::has_unsaved_comments) {
                        self.view_request(view, ViewRequest::Close);
                    } else {
                        self.close_view(view);
                    }
                }
                // Images in memory would keep their place although nobody can see them.
                self.loader.forget_closed();
                films::films().close();
            }
            Request::StudyChanged(study) => self.studies_changed(vec![study]),
            Request::StudiesChanged(studies) => self.studies_changed(studies),
            Request::SaveSettings => self.save_settings(),
        }
    }

    fn list_in_front(&mut self) {
        self.set_full_screen(None);
        self.show(Tab::Studies);
        let ctx = self.tasks.bus.ctx();
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }

    fn pick(&mut self, dialog: fn(&Tasks) -> Result<(), String>) {
        if std::mem::replace(&mut self.picking, true) {
            return;
        }
        if let Err(e) = dialog(&self.tasks) {
            self.picking = false;
            self.trouble = Some(e);
        }
    }

    /// All studies that are open. The one that was in front before is again.
    pub fn show_viewers(&mut self) {
        let docked = |t: &Tab| matches!(t, Tab::View(_));
        let tabs = self.windows.dock.iter_all_tabs().map(|t| *t.1);
        let last = self.last_view.map(Tab::View);
        let all: Vec<Tab> = tabs.filter(docked).collect();
        let front = last.filter(|t| all.contains(t)).or(all.last().copied());
        if let Some(tab) = front {
            self.windows.show_tab(tab);
        }
        let ctx = self.tasks.bus.ctx();
        for tab in self.windows.torn_off.iter().filter(|t| docked(t)) {
            ctx.send_viewport_cmd_to(tab.viewport(), ViewportCommand::Focus);
        }
    }

    /// Files with ROIs are for the study in the window, all others for the library.
    fn take_dropped_files(&mut self, ctx: &egui::Context, shown: Option<Tab>) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            let files = i.raw.dropped_files.iter();
            files.map(|f| f.path().to_owned()).collect()
        });
        let (rois, dropped): (Vec<_>, Vec<_>) =
            dropped.into_iter().partition(|p| roi::is_horos_file(p));
        if !rois.is_empty() {
            match shown {
                Some(Tab::View(id)) if self.views.contains_key(&id.0) => {
                    self.with_view(id, |view, _| view.rois_mut().open_files(rois));
                }
                _ => self.trouble = Some(roi::refused_without_image(&rois).into()),
            }
        }
        if dropped.is_empty() {
            return;
        }
        if matches!(
            self.shelf,
            Shelf::Failed(_) | Shelf::Lost(_) | Shelf::NoCopy(_)
        ) {
            let text = "Nothing was imported, because the library is not open.";
            self.trouble = Some(text.into());
        } else {
            // While the library is being opened, they wait.
            self.import_chosen(dropped);
        }
    }

    fn drop_hint(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-hint"));
        let painter = ctx.layer_painter(layer);
        let rect = ctx.content_rect();
        painter.rect_filled(rect, 0.0, egui::Color32::from_black_alpha(170));
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "Drop to import",
            theme::font(20.0),
            theme::TEXT,
        );
    }

    /// What has to be visible in every window, and why.
    fn notes(&self) -> Vec<(String, String)> {
        let mut notes = vec![("Not for diagnostic use".to_owned(), String::new())];
        if let Shelf::Open(library) = &self.shelf
            && let Some(loss) = library.loss()
        {
            let why = format!("{loss} Start the viewer again to repair it.");
            notes.push(("Library: only for reading".into(), why));
        }
        notes.extend(self.graphics_note.clone());
        let features = Kind::ALL.iter();
        notes.extend(features.filter_map(|k| self.features.get(*k).warning()));
        notes
    }

    fn standing_notes(&self, ui: &mut Ui) {
        // The first one is on the page of a patient already.
        let first = usize::from(self.only_patients_in_front());
        for (text, why) in self.notes().into_iter().skip(first) {
            let chip = theme::chip(ui, &text, theme::WARN);
            if !why.is_empty() {
                chip.on_hover_text(why);
            }
        }
    }

    /// Above the status bar, because all of the path has to be readable. Other messages do not
    /// come here: the images would change their size each time.
    fn copy_notice_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                self.copy_notice = None;
            } else if let Some(notice) = &self.copy_notice {
                ui.add(egui::Label::new(notice).wrap());
            }
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            // Images have them on their own.
            if !self.only_studies_in_front() {
                self.standing_notes(ui);
            }
            self.report_button(ui);
            if let Some(trouble) = &self.trouble {
                ui.colored_label(theme::ERROR, trouble);
                if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                    self.trouble = None;
                }
            }
            if let Some(notice) = &self.notice {
                ui.colored_label(theme::TEXT, notice);
                if theme::tool(ui, theme::Close, false, "Close message").clicked() {
                    self.notice = None;
                }
            }
            self.with_features(|features, cx| {
                for kind in Kind::ALL {
                    features.get_mut(*kind).status(ui, cx);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(importing) = &self.importing
                    && importing.ui(ui)
                {
                    self.browser_request(Request::CancelImport);
                }
                if self.importing.is_some() && !self.open_next.is_empty() {
                    ui.colored_label(theme::DIM, "More files will be opened afterwards");
                }
            });
        });
    }

    /// The user closes the main window. It stays until the work has ended, so that nobody
    /// starts the program again while the library is still in use.
    fn close_when_ready(&mut self, ctx: &egui::Context) {
        let asked = ctx.input(|i| i.viewport().close_requested());
        if !asked && self.closing.is_none() || self.ended {
            return;
        }
        if asked && self.next.take().is_some() {
            // The program ends instead, and has less time for it.
            self.closing = Some(Instant::now());
        }
        self.begin_close();
        // ROIs are saved by the logic of their view, and only the user can answer its questions,
        // however long that takes. Nothing else needs a frame. Every look at it from a new one
        // costs that frame, and closing by command two more: a second for each on a busy
        // computer or without a graphics card.
        let wait = if asked { CLOSE_AT_ONCE } else { CLOSE_STEP };
        let started = Instant::now();
        while !self.is_leaving_rois() && !self.busy().is_empty() && started.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(5));
        }
        let asks = self.views.values().find(|v| v.asks()).map(|v| v.id);
        if let Some(id) = asks {
            self.show(Tab::View(id));
        }
        if self.busy().is_empty() && asks.is_none() {
            if self.next.is_some() {
                self.ended = true;
                ctx.request_repaint();
            } else if !asked {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        } else {
            if asked {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            ctx.request_repaint_after(Duration::from_millis(20));
        }
    }

    fn is_leaving_rois(&self) -> bool {
        self.views.values().any(StudyView::is_leaving)
    }

    fn begin_close(&mut self) {
        if self.closing.is_none() {
            self.closing = Some(Instant::now());
            timing::closing("begun");
            if let Some(desk) = &self.desk {
                desk.close();
            }
            if self.features.arrange.is_unsaved() {
                // Nobody asks for it any more. It is one small file.
                let _ = self.settings.save(&self.folder);
            }
            self.cancel_import();
            self.completion.stop();
            for kind in Kind::ALL {
                self.features.get_mut(*kind).begin_close();
            }
            for view in self.views.values_mut() {
                view.leave(Leaving::Program);
            }
        }
        if let Shelf::Open(library) = &self.shelf {
            self.browser.save_writing(Services {
                library,
                tasks: &self.tasks,
                loader: &self.loader,
            });
        }
        // It is to have the ROIs too, however long they took.
        if self.copying.is_none() && !self.is_leaving_rois() {
            self.copying = Some(Instant::now());
            if let Shelf::Open(library) = &self.shelf {
                self.backups.at_the_end(library, &self.tasks);
            }
        }
    }

    /// What the end of the program waits for. Nothing after some time, whatever happens.
    fn busy(&self) -> Vec<&'static str> {
        let waited = self.closing.map_or(Duration::ZERO, |c| c.elapsed());
        let changes = self.next.is_some();
        let (import, feature) = match changes {
            true => (CHANGE_GRACE, CHANGE_GRACE),
            false => (IMPORT_GRACE, FEATURE_GRACE),
        };
        let mut busy = Vec::new();
        if changes && self.browser.is_changing() {
            // It would go on without anybody who hears how it ended.
            busy.push("Ending the changes to the studies");
        }
        if waited < import && self.importing.as_ref().is_some_and(|i| !i.is_finished()) {
            busy.push("Stopping the import");
        }
        if self.is_leaving_rois() {
            // It ends in any case: with a new version, or with a question.
            busy.push("Saving ROIs and comments");
        }
        if waited < feature {
            if !changes && self.browser.is_saving_text() {
                busy.push("Saving a comment");
            }
            if self.completion.is_running() {
                busy.push("Reading the files of a study");
            }
            let features = Kind::ALL.iter().map(|k| self.features.get(*k));
            busy.extend(features.filter_map(Feature::closing));
        }
        // Not begun yet, it waits for the ROIs above.
        let copying = self.copying.map_or(Duration::ZERO, |c| c.elapsed());
        if copying < COPY_GRACE && self.backups.is_running() {
            busy.push("Copying the database");
        }
        busy
    }

    /// The end, however it came about. Most often there is nothing left to wait for.
    pub fn close(&mut self) {
        // The program ends before the next one could begin.
        self.next = None;
        // Each saves its ROIs first, and nobody can be asked any more.
        self.views.clear();
        self.begin_close();
        while !self.busy().is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
        timing::closing("work ended");
        self.backups.stop();
        // Threads that still work with it would keep it from being closed.
        if let Shelf::Open(library) = &self.shelf {
            library.checkpoint();
        }
        timing::closing("database written");
    }
}

/// The answer comes as [`Message::Picked`].
fn folder_dialog(tasks: &Tasks) -> Result<(), String> {
    // Made on this thread, as macOS demands, and awaited on another one.
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Import a folder")
        .pick_folder();
    tasks.detached("folder-dialog", move |bus| {
        let folder = pollster::block_on(dialog);
        let folder = folder.map(|f| f.path().to_owned());
        bus.send(Message::Picked(folder.into_iter().collect()));
    })
}

/// As [`folder_dialog`], for files.
fn files_dialog(tasks: &Tasks) -> Result<(), String> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_title("Import files")
        .pick_files();
    tasks.detached("files-dialog", move |bus| {
        let files = pollster::block_on(dialog).unwrap_or_default();
        let files = files.iter().map(|f| f.path().to_owned());
        bus.send(Message::Picked(files.collect()));
    })
}

/// Where the report of an import was drawn last.
pub fn report_rect(ctx: &egui::Context) -> Option<egui::Rect> {
    // As egui makes it from the name of the window.
    let id = egui::Id::unique("import-report".into_atoms().text());
    ctx.memory(|m| m.area_rect(id))
}

fn has_problems(report: &Report) -> bool {
    let s = &report.summary;
    s.failed > 0 || s.conflicts > 0 || s.stopped.is_some()
}

fn open_window(info: &egui::ViewportInfo) -> OpenWindow {
    OpenWindow {
        size: info.inner_rect.map_or([0.0; 2], |r| r.size().into()),
        maximised: info.maximized == Some(true),
    }
}

pub fn viewport_id(view: ViewId) -> ViewportId {
    Tab::View(view).viewport()
}

struct Tabs<'a> {
    app: &'a mut App,
    keys: Option<Tab>,
    requests: &'a mut Vec<Request>,
    views: &'a mut Vec<(ViewId, ViewRequest)>,
    closed: &'a mut Vec<FeatureTab>,
    names: &'a tabs::Names,
    /// Which tabs are in front, when there is a list of all.
    fronts: Option<&'a DockState<Tab>>,
}

/// Windows that say themselves what has to be visible in them.
fn has_own_notes(tab: Tab) -> bool {
    match tab {
        Tab::View(_) => true,
        Tab::Feature(tab) => matches!(tab.0, Kind::Mpr | Kind::Volume3d | Kind::Cpr),
        Tab::Studies => false,
    }
}

impl TabViewer for Tabs<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        match tab {
            Tab::Studies => egui::Id::unique("studies"),
            Tab::View(id) => egui::Id::unique(("view", *id)),
            Tab::Feature(tab) => egui::Id::unique(("feature", *tab)),
        }
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        self.names.shown(*tab).into()
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        let (whole, shown) = (self.names.whole(*tab), self.names.shown(*tab));
        if whole != shown {
            response.clone().on_hover_text(whole);
        }
    }

    fn add_popup(&mut self, ui: &mut Ui, _: egui_dock::NodePath) {
        if let Some(dock) = self.fronts {
            self.app.all_tabs_menu(ui, dock, self.names);
        }
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        match *tab {
            Tab::Studies => {
                let keys = self.keys == Some(Tab::Studies);
                let requests = self
                    .app
                    .with_browser(keys, |browser, cx| browser.ui(ui, cx));
                self.requests.extend(requests);
            }
            Tab::View(_) | Tab::Feature(_) => {
                let keys = self.keys == Some(*tab);
                self.views
                    .append(&mut self.app.draw_tab(ui, *tab, false, keys));
            }
        }
    }

    fn is_closeable(&self, tab: &Tab) -> bool {
        *tab != Tab::Studies
    }

    fn on_close(&mut self, tab: &mut Tab) -> OnCloseResponse {
        match tab {
            Tab::Studies => {}
            Tab::View(id) => {
                self.views.push((*id, ViewRequest::Close));
                // The view says when it can go.
                return OnCloseResponse::Ignore;
            }
            Tab::Feature(tab) => self.closed.push(*tab),
        }
        OnCloseResponse::Close
    }

    /// Scrolling belongs to the lists and images.
    fn scroll_bars(&self, _: &Tab) -> [bool; 2] {
        [false, false]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_view_is_in_one_place() {
        let (a, b) = (Tab::View(ViewId(1)), Tab::Feature(FeatureTab(Kind::Mpr, 1)));
        let mut w = Windows::new();
        w.show_tab(a);
        w.show_tab(b);
        let docked = |w: &Windows| w.dock.iter_all_tabs().map(|t| *t.1).collect::<Vec<_>>();
        assert_eq!(docked(&w).len(), 3);
        w.tear_off(a);
        w.tear_off(a);
        assert_eq!(w.torn_off, [a]);
        assert_eq!(docked(&w), [Tab::Studies, b]);

        // What egui_dock does when a tab is dropped outside the dock.
        for tab in [b, Tab::Studies] {
            let path = w.dock.find_tab(&tab).unwrap();
            w.dock.detach_tab(path, egui::Rect::EVERYTHING);
        }
        w.adopt_floating();
        assert_eq!(w.torn_off, [a, b]);
        assert_eq!(docked(&w), [Tab::Studies]);

        w.dock(b);
        w.dock(b);
        assert_eq!((w.torn_off.clone(), docked(&w).len()), (vec![a], 2));
        assert_eq!(w.focused(), Some(b));
        w.remove(a);
        w.remove(b);
        assert_eq!((w.torn_off.len(), docked(&w)), (0, vec![Tab::Studies]));
    }

    use crate::browser::tests::{idle, small};
    use crate::testing::{Program, app, until};
    use viewer_library::questions_of_this_thread as asked;

    fn studies(p: &mut Program) -> Vec<StudyId> {
        let all = app(p).browser.total().unwrap();
        let rows = (0..all).map(|i| app(p).browser.row(i).unwrap().id);
        rows.collect()
    }

    fn settled(p: &mut Program) {
        until(p, "views", |a| {
            a.merges_asked == 0 && a.views.values().all(StudyView::settled)
        });
        idle(p);
    }

    /// One study is opened, and merged into another one after that. Nothing that is told about
    /// studies, however many, is asked on the thread of the window.
    #[test]
    fn many_changes_and_a_deletion_do_not_ask_on_the_windows_thread() {
        let folder = tempfile::tempdir().unwrap();
        let mut p = small(folder.path(), 40);
        let all = studies(&mut p);
        let (part, whole) = (all[0], all[1]);
        let view = app(&mut p).open(part, None).unwrap();
        settled(&mut p);
        let library = app(&mut p).library().unwrap().clone();
        library.merge_studies(whole, &[part]).unwrap();

        let before = asked();
        app(&mut p).browser_request(Request::StudyChanged(whole));
        assert!(app(&mut p).merges_asked > 0);
        settled(&mut p);
        assert_eq!(app(&mut p).shown_as(part), whole);
        app(&mut p).browser_request(Request::StudiesChanged(all.clone()));
        app(&mut p).tell_views(News::Arrived, all.clone());
        app(&mut p).browser.select_all();
        app(&mut p)
            .browser
            .set_status(viewer_library::StudyStatus::Reviewed);
        settled(&mut p);
        assert_eq!(asked(), before);

        // The one that it is shown in is deleted, so its images are not left open.
        app(&mut p).browser_request(Request::CloseStudies(vec![all[2]]));
        assert!(app(&mut p).view(view).is_some());
        app(&mut p).show(Tab::Studies);
        app(&mut p).browser.refresh();
        idle(&mut p);
        let at = studies(&mut p).iter().position(|s| *s == whole).unwrap();
        app(&mut p).browser.select(at as u32, whole);
        let before = asked();
        app(&mut p).browser.ask_delete();
        idle(&mut p);
        app(&mut p).browser.confirm_delete().unwrap();
        until(&mut p, "deleted", |a| a.browser.total() == Some(38));
        assert!(app(&mut p).view(view).is_none());
        assert_eq!(asked(), before);
    }

    /// Studies and views of two libraries have the same numbers.
    #[test]
    fn an_answer_about_another_library_changes_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let mut p = small(folder.path(), 3);
        let all = studies(&mut p);
        let view = app(&mut p).open(all[0], None).unwrap();
        settled(&mut p);
        let answer = |opened| Shown {
            opened,
            news: News::Changed,
            views: vec![view],
            merged: [(all[0], all[1])].into(),
        };
        let opened = app(&mut p).opened;
        let bus = app(&mut p).tasks.bus.clone();
        bus.send(Message::Shown(answer(opened - 1)));
        p.step();
        assert_eq!(app(&mut p).shown_as(all[0]), all[0]);
        assert!(app(&mut p).view(view).unwrap().settled());
        // One about this library is taken.
        app(&mut p).receive(Message::Shown(answer(opened)));
        assert_eq!(app(&mut p).shown_as(all[0]), all[1]);
        assert!(!app(&mut p).view(view).unwrap().settled());
        settled(&mut p);
    }

    /// More images come for the series that is shown with a ROI, in an MPR and in 3D, while the
    /// pages for sharing and arrangement are open. Each of them is in front during an import.
    #[test]
    fn no_page_asks_on_the_windows_thread_during_an_import() {
        use crate::feature::{Command, Request as Ask};
        use crate::testing::{make_test_data, with_data};
        use make_test_data::volume3d as data;

        let folder = tempfile::tempdir().unwrap();
        let mut p = with_data(folder.path(), data::STUDIES, data::make);
        let library = app(&mut p).library().unwrap().clone();
        let uid = "2.25.301794261948172.4000";
        let study = library.studies_by_study_instance_uid(uid).unwrap()[0].id;
        let all = library.series(study).unwrap();
        let series = all.iter().find(|s| s.description == "Straight").unwrap().id;

        for kind in [Kind::Mpr, Kind::Volume3d] {
            app(&mut p).request(Ask::To(kind, Command::OpenSeries(series)));
            p.step();
        }
        let pages = [
            FeatureTab(Kind::Web, crate::web::TAB),
            FeatureTab(Kind::Arrange, crate::arrange::PROTOCOLS),
            FeatureTab(Kind::Arrange, crate::arrange::WORKSPACES),
        ];
        for page in pages {
            app(&mut p).request(Ask::Show(page));
            p.step();
        }
        let view = app(&mut p).open(study, Some(series)).unwrap();
        settled(&mut p);
        let view = app(&mut p).views.get_mut(&view.0).unwrap();
        view.rois_mut().set_tool(Some(viewer_roi_tools::Tool::Oval));
        until(&mut p, "all pages", |a| {
            let open = [Kind::Mpr, Kind::Volume3d, Kind::Web, Kind::Arrange];
            open.into_iter().all(|k| a.features.get(k).settled())
        });
        let tabs = app(&mut p).windows.dock.iter_all_tabs();
        let tabs: Vec<Tab> = tabs.map(|t| *t.1).collect();
        assert_eq!(tabs.len(), 7, "{tabs:?}");

        for (round, tab) in tabs.into_iter().enumerate() {
            app(&mut p).show(tab);
            p.run_steps(3);
            app(&mut p).report = None;
            let more = folder.path().join(format!("more-{round}"));
            make_test_data::browser::make_some(&more, 10 + round as u32).unwrap();
            let before = asked();
            app(&mut p).import(vec![more]);
            until(&mut p, "import", |a| a.report.is_some());
            app(&mut p).request(Ask::ImagesArrived(study));
            app(&mut p).request(Ask::StudyChanged(study));
            // The study itself is only drawn when it is in front.
            until(&mut p, "answers", |a| a.merges_asked == 0);
            p.run_steps(5);
            assert_eq!(asked(), before, "{tab:?}");
        }
    }
}
