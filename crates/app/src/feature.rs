//! What a feature with its own tabs has to offer, and how features ask for things.
//!
//! A new feature needs its folder, `mod` in `main.rs`, one line in [`features!`] below, and
//! its settings in `settings.rs`. A part of `--flow` with its data is optional.
//!
//! Work on other threads reports through a mailbox of the feature, see
//! [`crate::tasks::Bus::mailbox`], and is taken over in [`Feature::logic`].

use crate::arrange::workspaces::Opened;
use crate::browser::{self, Activity, date};
use crate::look::search;
use crate::mpr::look::SavedLook;
use crate::roi::Place;
use crate::settings::Settings;
use crate::tasks::Services;
use crate::viewer::fusion::other_patient;
use crate::viewer::{SavedView, ViewId};
use crate::{documents, made, mail, metadata, movie};
use eframe::egui::{Button, Ui, ViewportId};
use eframe::egui_wgpu::RenderState;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use viewer_engine::Windowing;
use viewer_engine::person_name;
use viewer_library::{ImageId, Library, SeriesId, SeriesRow, StudyId};
use viewer_mpr::View;

/// Defines [`Kind`] and [`Features`].
macro_rules! features {
    ($($(#[$cfg:meta])* $kind:ident, $field:ident: $feature:ty;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Kind {
            $($(#[$cfg])* $kind,)*
        }

        impl Kind {
            pub const ALL: &[Kind] = &[$($(#[$cfg])* Kind::$kind,)*];
        }

        #[derive(Default)]
        pub struct Features {
            $($(#[$cfg])* pub $field: $feature,)*
        }

        impl Features {
            pub fn get(&self, kind: Kind) -> &dyn Feature {
                match kind {
                    $($(#[$cfg])* Kind::$kind => &self.$field,)*
                }
            }

            pub fn get_mut(&mut self, kind: Kind) -> &mut dyn Feature {
                match kind {
                    $($(#[$cfg])* Kind::$kind => &mut self.$field,)*
                }
            }
        }
    };
}

features! {
    Pacs, pacs: crate::pacs::Pacs;
    Mpr, mpr: crate::mpr::Mpr;
    Volume3d, volume3d: crate::volume3d::Volume3d;
    Cpr, cpr: crate::cpr::Cpr;
    Print, print: crate::print::Print;
    Media, media: crate::media::Media;
    Report, report: crate::report::Report;
    Migrate, migrate: crate::migrate::Migrate;
    Movie, movie: crate::movie::Movie;
    MetaData, meta_data: crate::metadata::MetaData;
    Documents, documents: crate::documents::Documents;
    Web, web: crate::web::Web;
    Mail, mail: crate::mail::Mail;
    Plugins, plugins: crate::plugins::Plugins;
    Control, control: crate::control::Control;
    Arrange, arrange: crate::arrange::Arrange;
    // REGISTER: features with tabs.
    #[cfg(test)]
    Probe, probe: crate::testing::Probe;
}

/// What becomes of a page when another one of its kind is asked for, so that they do not pile up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// It is for something else, at work, or has choices that would be lost.
    Stays,
    /// It is about the same images, and is shown again with its choices.
    IsTheOne,
    /// It has done its work, or nobody has chosen anything in it. The new one takes its place.
    Goes,
}

/// What a page is, with the patient and the day of the study, for its tab. As the windows for
/// volumes have it.
pub fn titled(kind: &str, library: &Library, study: StudyId) -> String {
    let row = library.study(study).ok().flatten();
    let row = row.map(|r| (person_name(&r.patient_name), date(&r.study_date)));
    let (name, day) = row.unwrap_or_default();
    let parts = [kind, name.trim(), day.trim()];
    let parts: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    parts.join("  ")
}

/// A tab, which can also be in a native window. The feature gives the number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FeatureTab(pub Kind, pub u32);

impl FeatureTab {
    /// Its native window, when it has one.
    pub fn viewport(self) -> ViewportId {
        ViewportId::from_hash_of(("feature", self))
    }
}

/// Everything happens on the UI thread, so nothing here may take long.
pub trait Feature {
    /// For the title of native windows, which other programs can see. Never names a patient.
    fn name(&self) -> &'static str;

    /// The title of a tab. It may name the patient.
    fn title(&self, _tab: u32) -> String {
        self.name().into()
    }

    /// The library is open. Called once, before everything below.
    fn start(&mut self, _: &mut FeatureContext) {}

    /// Before each frame, also while no tab is open or the windows are hidden.
    fn logic(&mut self, _: &mut FeatureContext) {}

    fn command(&mut self, _: Command, _: &mut FeatureContext) {}

    /// An import by the user has recorded new images of these studies.
    fn imported(&mut self, _: &[StudyId], _: &mut FeatureContext) {}

    /// Draws a tab. Behind it is [`crate::theme::PANEL`] in the main window, but nothing in a
    /// native one, so there the feature fills what it leaves free. The application does not,
    /// because each layer over the whole window costs 0.1 s on a software adapter.
    fn ui(&mut self, tab: u32, ui: &mut Ui, cx: &mut FeatureContext);

    /// The tab is gone. What belongs to it only should be given back.
    fn tab_closed(&mut self, _tab: u32) {}

    /// Something for the status bar of the main window. It is also the place for a button
    /// that opens a tab.
    fn status(&mut self, _: &mut Ui, _: &mut FeatureContext) {}

    /// [`Self::status`] has something to say now. While images fill the window, the status bar
    /// is only there for that.
    fn has_status(&self) -> bool {
        false
    }

    /// Work that goes on, for the list "Activity" beside the studies.
    fn activity(&self) -> Vec<Activity> {
        Vec::new()
    }

    /// A warning that must be in sight in every window as long as it holds: a few words, and
    /// what they mean.
    fn warning(&self) -> Option<(String, String)> {
        None
    }

    /// What it does for others, or again and again, while this library is open: such as "The web
    /// server on port 8080". It ends when the user opens another one.
    fn serves(&self) -> Option<String> {
        None
    }

    /// Nothing that a tab shows is on its way any more. For `--flow` and tests.
    fn settled(&self) -> bool {
        true
    }

    /// A user sees the result of the last input, perhaps in a coarse picture that is marked as
    /// such and gets better. `--flow` measures the time until then.
    fn answered(&self) -> bool {
        self.settled()
    }

    /// What it does or waits for, for the output of `--flow`. Without patient data.
    fn state(&self) -> String {
        String::new()
    }

    /// Fails the step of `--flow`.
    fn error(&self) -> Option<String> {
        None
    }

    /// The program is about to end: stop what runs, without waiting for it.
    fn begin_close(&mut self) {}

    /// What the program still has to wait for, in a few words. It is asked again and again
    /// until there is nothing or the time is up, and must not depend on [`Self::logic`].
    fn closing(&self) -> Option<&'static str> {
        None
    }

    /// What is needed to show the same again after a new start of the program. Ids, but no
    /// names, as it goes into a file.
    fn save(&self) -> Value {
        Value::Null
    }

    /// After [`Self::start`]: makes what was saved, with the same numbers of tabs. The
    /// application then puts the tabs where they were.
    fn restore(&mut self, _saved: &Value, _: &mut FeatureContext) {}
}

/// What a feature works with.
#[allow(dead_code)] // Until PACS and MPR use all of it.
pub struct FeatureContext<'a> {
    /// Also has [`Services::ask`].
    pub services: Services<'a>,
    /// All of them; a feature changes only its own. Save with [`Request::SaveSettings`].
    pub settings: &'a mut Settings,
    /// Device, queue and format of the windows. None in tests without a GPU.
    pub gpu: Option<&'a RenderState>,
    /// The rest is about the tab that is drawn.
    pub own_window: bool,
    /// Whether keys pressed now are meant for this tab.
    pub keys: bool,
    pub full_screen: bool,
    /// What has to be visible in every window, and why.
    pub notes: Vec<(String, String)>,
}

/// What everybody can ask for with [`Services::ask`]. It is done before the next frame.
#[derive(Clone, Debug)]
#[allow(dead_code)] // Until PACS, MPR, viewer and study list use them.
pub enum Request {
    /// Or shows the study when it is open already.
    OpenStudy(StudyId, Option<SeriesId>),
    /// Shows this image in the view of its study, and opens that when there is none.
    OpenImage(StudyId, SeriesId, Place),
    /// Views that show the series go to the image at this point of the patient, in mm as in
    /// DICOM.
    ShowPoint(SeriesId, [f64; 3]),
    /// The study list reads the library again.
    LibraryChanged,
    /// Files and folders, as they are.
    Import(Vec<PathBuf>),
    /// Open views of the study read it again.
    StudyChanged(StudyId),
    /// Open views of the study show what was added, and leave what is on the screen.
    ImagesArrived(StudyId),
    /// The same for all open studies, when it is not known which ones have got more.
    StudiesArrived,
    SaveSettings,
    /// The list of studies comes to the front.
    ShowStudies,
    /// The list, with the studies of the patient that the order names.
    ShowOnly(Vec<StudyId>),
    /// Something that the user should know, and that is no trouble.
    Notice(String),
    /// A message for the user in the status bar. Without patient data.
    Trouble(String),
    /// Opens the tab, or brings it to the front.
    Show(FeatureTab),
    Close(FeatureTab),
    /// To a native window.
    TearOff(FeatureTab),
    /// Back to the main window.
    Dock(FeatureTab),
    /// The tab covers the screen.
    FullScreen(FeatureTab, bool),
    /// A call on the graphics device said that it is lost. The program then starts itself again
    /// with what is open. It also notices by itself, a little later.
    DeviceLost,
    /// The earlier study that a hanging protocol wants beside the one in this view.
    OpenPrevious(ViewId, StudyId),
    /// Instead of what is open.
    OpenWorkspace(Box<Opened>),
    /// For another feature.
    To(Kind, Command),
}

/// How MPR is to begin when another window opens it for one of its images.
#[derive(Clone, Debug, PartialEq)]
pub struct Planes {
    pub series: SeriesId,
    /// A series on top.
    pub over: Option<SeriesId>,
    /// One view alone instead of three.
    pub view: Option<View>,
    /// A point of the patient, in the coordinates of the series.
    pub at: Option<[f64; 3]>,
    pub window: Option<Windowing>,
    /// The user has set this window. Without that it is the one of the files.
    pub set: bool,
    /// The colour table of the images and whether they are inverted. `None` keeps what the
    /// window begins with.
    pub colours: Option<(Option<String>, bool)>,
    /// Window, colours and opacity of the series on top.
    pub look_on_top: Option<(SavedLook, f32)>,
}

impl Planes {
    /// Three views of a series as MPR begins by itself.
    pub fn of(series: SeriesId) -> Self {
        Self {
            series,
            over: None,
            view: None,
            at: None,
            window: None,
            set: false,
            colours: None,
            look_on_top: None,
        }
    }

    /// Only the window and the colours: the place, and what lies on top, as the volume begins
    /// by itself.
    pub fn whole(self) -> Self {
        Self {
            over: None,
            view: None,
            at: None,
            look_on_top: None,
            ..self
        }
    }
}

/// What features can do for the study list, the viewer and each other.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // Until the study list, the viewer and the features use them.
pub enum Command {
    /// The feature without anything to work on, for example from a menu.
    Open,
    /// For MPR, 3D and curved reformation.
    OpenSeries(SeriesId),
    /// For MPR.
    OpenPlanes(Planes),
    /// 3D that begins with volume rendering instead of the projection of the largest value.
    OpenRendering(SeriesId),
    /// 3D with the window and the colours of the images it is opened from: volume rendering,
    /// or the projection of the largest value.
    OpenVolume(Planes, bool),
    /// 3D with the ROIs of this name as a body.
    ShowBody(SeriesId, String),
    /// 3D Endoscopy: from inside a hollow organ or a vessel.
    OpenEndoscopy(SeriesId),
    /// Moves the crosshair of open tabs with this series. The position is that of the patient
    /// in mm, as in DICOM.
    ShowPosition(SeriesId, [f64; 3]),
    /// The base, and the series over it.
    Fuse(SeriesId, SeriesId),
    /// For PACS.
    SendStudies(Vec<StudyId>),
    /// Only these series, each with the study that it is in. For PACS.
    SendSeries(Vec<(StudyId, SeriesId)>),
    /// The same dialog, to send as a routing rule says.
    ApplyRule(Vec<StudyId>),
    /// Lets accounts of the web server see these studies. For the web server.
    ShareStudies(Vec<StudyId>),
    /// Fetches a study of the selected patient from the node that has it, and opens it. By
    /// its UID.
    FetchDistant(String),
    /// De-identified copies in a folder.
    Anonymize(Vec<StudyId>),
    /// What a link asks for. For the control by other programs.
    Link(viewer_control::Order),
    /// Asks the chosen nodes for the studies of this patient. For PACS.
    QueryPatient(viewer_pacs::PatientKey),
    /// Lists what a node has. For PACS.
    Browse(viewer_pacs::NodeId),
    /// Puts a node into the fields of its page. For PACS.
    EditNode(viewer_pacs::NodeId),
    /// To this node, after a question.
    SendTo(viewer_pacs::NodeId, Vec<StudyId>),
    /// With `shown`, printing can begin with what a view has on the screen.
    Print {
        study: StudyId,
        shown: Option<Box<SavedView>>,
    },
    /// To a folder, disc image or archive.
    Export(Vec<StudyId>),
    ExportSeries(Vec<SeriesId>),
    /// The values of the pixels, with a description beside them.
    ExportRaw(Vec<StudyId>),
    ExportSeriesRaw(Vec<SeriesId>),
    /// A disc image, which the system burns.
    Burn(Vec<StudyId>),
    /// Files, folders and discs. Those with a DICOMDIR let the user choose, the others are
    /// imported.
    ReadMedia(Vec<PathBuf>),
    /// A series as a film, as a viewer shows it.
    Movie {
        study: StudyId,
        series: SeriesId,
        shown: Option<Box<movie::Shown>>,
    },
    /// Images as files, as a viewer shows them, or all of a study or series.
    Images {
        study: StudyId,
        series: Option<SeriesId>,
        shown: Option<Box<movie::Shown>>,
        format: movie::Format,
    },
    /// The same pictures as DICOM images in their study.
    Capture {
        study: StudyId,
        series: Option<SeriesId>,
        shown: Option<Box<movie::Shown>>,
        which: (movie::Extent, movie::Pictures),
        /// The new images are to be key images.
        mark: bool,
    },
    /// The image in front as a picture for the clipboard, with the patient's name or without.
    Copy {
        study: StudyId,
        series: SeriesId,
        shown: Box<movie::Shown>,
        named: bool,
    },
    /// Pictures that a window for volumes has made, for the pages of [`Command::Print`] and
    /// [`Command::Images`].
    Made(Arc<made::Made>),
    /// The window with this tab makes such a picture of what is in front.
    HandOn(u32, made::To),
    /// Another command of this kind, for pictures that go into an e-mail and not into a folder.
    ForMail(Box<Command>),
    /// Studies for an e-mail. With what asks for pictures of them, if that is possible.
    Mail {
        studies: Vec<StudyId>,
        pictures: Option<Box<Command>>,
    },
    /// Pictures that were written for an e-mail.
    MailPictures(mail::Pictures),
    /// All elements of an image: that of the viewer, which it then follows, the first of a
    /// series, or the first of a study.
    MetaData {
        study: StudyId,
        series: Option<SeriesId>,
        image: Option<ImageId>,
        view: Option<ViewId>,
    },
    /// The structured reports of a study as text, beginning with those of a series.
    Documents(StudyId, Option<SeriesId>),
    /// The reports of a study, and the way to a new one.
    Reports(StudyId),
    /// Shows the panel of a plug-in, over the images of a view or as a tab.
    RunPlugin {
        hash: String,
        study: StudyId,
        view: Option<ViewId>,
    },
}

/// Menu entries that open chosen series in another feature. For the study list, and for a menu
/// of the viewer. Nothing is drawn when there is nothing to offer.
pub fn series_entries(ui: &mut Ui, services: Services, series: &[SeriesRow]) {
    let ask = |command| services.ask(Request::To(Kind::Mpr, command));
    match series {
        [one] => {
            // The feature says why when the images do not make a volume.
            let open = Button::new("Open in MPR");
            if ui.add_enabled(one.frame_count > 1, open).clicked() {
                ask(Command::OpenSeries(one.id));
            }
            let open = Button::new("Open in curved MPR");
            if ui.add_enabled(one.frame_count > 1, open).clicked() {
                services.ask(Request::To(Kind::Cpr, Command::OpenSeries(one.id)));
            }
            let open = Button::new("Open in 3D");
            if ui.add_enabled(one.frame_count > 1, open).clicked() {
                services.ask(Request::To(Kind::Volume3d, Command::OpenSeries(one.id)));
            }
        }
        [a, b] => {
            // MPR refuses those of two studies itself.
            let one = a.study != b.study || other_patient(a) == other_patient(b);
            let possible = one && a.frame_count > 1 && b.frame_count > 1;
            ui.add_enabled_ui(possible, |ui| {
                search::sub(ui, "Fuse in MPR", |ui| {
                    for (base, over) in [(a, b), (b, a)] {
                        let names = [over, base].map(|s| {
                            let title = browser::series_title(s);
                            format!("{} {title}", s.modality)
                        });
                        let text = format!("{} over {}", names[0], names[1]);
                        if ui.button(text).clicked() {
                            ask(Command::Fuse(base.id, over.id));
                        }
                    }
                });
            });
        }
        _ => {}
    }
    if let [one] = series {
        let export = Button::new("Export as JPEG, PNG or TIFF\u{2026}");
        if ui.add_enabled(one.frame_count > 0, export).clicked() {
            let format = movie::Format::Jpeg;
            services.ask(movie::ask_images(one.study, Some(one.id), format));
        }
        let mail = Button::new("Send by E-mail\u{2026}");
        if ui.add_enabled(one.frame_count > 0, mail).clicked() {
            let pictures = Command::Images {
                study: one.study,
                series: Some(one.id),
                shown: None,
                format: movie::Format::Jpeg,
            };
            services.ask(mail::ask(vec![one.study], Some(pictures)));
        }
        let export = Button::new("Movie Export\u{2026}");
        if ui.add_enabled(one.frame_count > 1, export).clicked() {
            services.ask(movie::ask(one.study, one.id));
        }
    }
    if let [one] = series
        && documents::may_have(one)
        && ui.button(documents::NAME).clicked()
    {
        services.ask(documents::ask(one.study, Some(one.id)));
    }
    if let [one] = series
        && ui.button("Meta-Data\u{2026}").clicked()
    {
        services.ask(metadata::ask(one.study, Some(one.id)));
    }
    let what = if series.len() == 1 {
        "series"
    } else {
        "these series"
    };
    let export = Button::new(format!("Export {what}…"));
    if ui.add_enabled(!series.is_empty(), export).clicked() {
        let ids = series.iter().map(|s| s.id).collect();
        services.ask(Request::To(Kind::Media, Command::ExportSeries(ids)));
    }
    let export = Button::new("Export to Raw Data\u{2026}");
    let images = series.iter().any(|s| s.frame_count > 0);
    if ui.add_enabled(images, export).clicked() {
        let ids = series.iter().map(|s| s.id).collect();
        services.ask(Request::To(Kind::Media, Command::ExportSeriesRaw(ids)));
    }
    if !series.is_empty() {
        let hint = "To a PACS node, with the ROIs on their images";
        let send = ui.button("Send series\u{2026}");
        if send.on_hover_text(hint).clicked() {
            let series = series.iter().map(|s| (s.study, s.id)).collect();
            services.ask(Request::To(Kind::Pacs, Command::SendSeries(series)));
        }
    }
}

/// In the menus of a study, of a result and in the menu bar.
pub const QUERY_PATIENT: &str = "Query this patient on the PACS\u{2026}";

/// The same for whole studies.
pub fn study_entries(ui: &mut Ui, services: Services, studies: &[StudyId]) {
    let hint = "To a PACS node, or as de-identified copies to a folder";
    let send = ui.add_enabled(!studies.is_empty(), Button::new("Send or de-identify…"));
    if send.on_hover_text(hint).clicked() {
        let command = Command::SendStudies(studies.to_vec());
        services.ask(Request::To(Kind::Pacs, command));
    }
    let print = Button::new("Print…");
    if ui.add_enabled(studies.len() == 1, print).clicked()
        && let [study] = studies
    {
        let command = Command::Print {
            study: *study,
            shown: None,
        };
        services.ask(Request::To(Kind::Print, command));
    }
    let marked = Button::new("Export ROI and Key Images as a DICOM Series\u{2026}");
    if ui.add_enabled(studies.len() == 1, marked).clicked()
        && let [study] = studies
    {
        services.ask(movie::ask_marked(*study, None));
    }
    let report = Button::new("Reports…");
    if ui.add_enabled(studies.len() == 1, report).clicked()
        && let [study] = studies
    {
        services.ask(Request::To(Kind::Report, Command::Reports(*study)));
    }
    let hint = "Structured reports of other programs as text, and PDFs";
    let read = ui.add_enabled(studies.len() == 1, Button::new(documents::NAME));
    if read.on_hover_text(hint).clicked()
        && let [study] = studies
    {
        services.ask(documents::ask(*study, None));
    }
    if ui
        .add_enabled(studies.len() == 1, Button::new("Meta-Data\u{2026}"))
        .clicked()
        && let [study] = studies
    {
        services.ask(metadata::ask(*study, None));
    }
    let hint = "In a new message of your mail program, without patient data unless you want it";
    let mail = Button::new("Send by E-mail\u{2026}");
    let mail = ui.add_enabled(!studies.is_empty(), mail);
    if mail.on_hover_text(hint).clicked() {
        services.ask(mail::ask(studies.to_vec(), None));
    }
    let hint = "To a folder, disc image or zip file with a DICOMDIR";
    let export = ui.add_enabled(!studies.is_empty(), Button::new("Export…"));
    if export.on_hover_text(hint).clicked() {
        let command = Command::Export(studies.to_vec());
        services.ask(Request::To(Kind::Media, command));
    }
    let hint = "The values of the pixels, with a text that says what is in the file";
    let raw = ui.add_enabled(
        !studies.is_empty(),
        Button::new("Export to Raw Data\u{2026}"),
    );
    if raw.on_hover_text(hint).clicked() {
        let command = Command::ExportRaw(studies.to_vec());
        services.ask(Request::To(Kind::Media, command));
    }
    let pictures = Button::new("Export as JPEG, PNG or TIFF\u{2026}");
    if ui.add_enabled(studies.len() == 1, pictures).clicked()
        && let [study] = studies
    {
        services.ask(movie::ask_images(*study, None, movie::Format::Jpeg));
    }
}
