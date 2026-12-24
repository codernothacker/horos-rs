//! Steps for folders and discs with a DICOMDIR, written and read. Data:
//! `examples/make_test_data/media.rs`.

use super::base::{Dock, ShowTab, TearOff};
use super::{Stage, Step};
use crate::app::App;
use crate::feature::{Command, FeatureContext, FeatureTab, Kind, Request};
use crate::media::export::{Kind as Made, Remark, What};
use crate::media::export_page::ExportPage;
use crate::media::import_page::ImportPage;
use crate::media::{Page, Purpose};
use eframe::egui;
use std::path::{Path, PathBuf};
use viewer_media::MediaProfile;
use viewer_roi::Shape;
use viewer_roi_store::Origin;

/// The tabs, by the order in which the steps open them.
const EXPORT: u32 = 1;
const DISC: u32 = 2;

/// The patient of the study with ROIs, which is exported alone.
const WITH_ROIS: &str = "EX-7003";

type Work = Box<dyn FnMut(&mut App) -> Result<(), String>>;
type Done = Box<dyn FnMut(&mut App) -> Result<bool, String>>;

/// A step that is one command.
struct Do {
    name: &'static str,
    begin: Work,
    done: Done,
}

impl Step for Do {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, _: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        (self.begin)(app)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        Ok(stage.settled(app) && (self.done)(app)?)
    }
}

fn step(
    name: &'static str,
    begin: impl FnMut(&mut App) -> Result<(), String> + 'static,
    done: impl FnMut(&mut App) -> Result<bool, String> + 'static,
) -> Box<dyn Step> {
    let (begin, done) = (Box::new(begin), Box::new(done));
    Box::new(Do { name, begin, done })
}

fn export<R>(
    app: &mut App,
    work: impl FnOnce(&mut ExportPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.media.pages.get_mut(&EXPORT) {
        Some(Page::Export(page)) => work(page, cx),
        _ => Err("the export is missing".into()),
    });
    done.ok_or("the library is not open")?
}

fn disc<R>(
    app: &mut App,
    work: impl FnOnce(&mut ImportPage, &mut FeatureContext) -> Result<R, String>,
) -> Result<R, String> {
    let done = app.with_features(|f, cx| match f.media.pages.get_mut(&DISC) {
        Some(Page::Import(page)) => work(page, cx),
        _ => Err("the disc is missing".into()),
    });
    done.ok_or("the library is not open")?
}

/// The room is known, so the button may be pressed.
fn ready(app: &mut App) -> Result<bool, String> {
    export(app, |page, _| match page.room() {
        Some(Err(why)) => Err(why.clone()),
        room => Ok(room.is_some()),
    })
}

/// Written, with this many files, and this many left out and to look at.
fn written(app: &mut App, wanted: [usize; 3]) -> Result<bool, String> {
    export(app, |page, _| {
        if let Some(why) = &page.wrong {
            return Err(why.clone());
        }
        let Some(outcome) = &page.outcome else {
            return Ok(false);
        };
        if let Some(why) = &outcome.stopped {
            return Err(why.clone());
        }
        let is = [
            outcome.report.files as usize,
            outcome.count(Remark::LeftOut),
            outcome.count(Remark::Look),
        ];
        if is != wanted {
            return Err(format!("written, left out, to look at: {is:?}"));
        }
        Ok(true)
    })
}

/// The first file with this name, in any folder below.
fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    let entries: Vec<_> = folder.read_dir().ok()?.flatten().collect();
    let own = entries.iter().find(|e| e.file_name() == name);
    own.map(std::fs::DirEntry::path).or_else(|| {
        let folders = entries.iter().map(std::fs::DirEntry::path);
        folders.filter(|p| p.is_dir()).find_map(|p| find(&p, name))
    })
}

/// Takes one image away, adds one that the DICOMDIR does not name, and lets an entry lead out
/// of the folder.
fn spoil(folder: &Path) -> Result<(), String> {
    let text = |e: std::io::Error| e.kind().to_string();
    let image = find(folder, "I0000003").ok_or("the export has no third image")?;
    std::fs::rename(&image, folder.join("extra.dcm")).map_err(text)?;
    let path = folder.join("DICOMDIR");
    let mut bytes = std::fs::read(&path).map_err(text)?;
    let id = b"\\S0000001\\R0000001\\I0000005";
    let at = bytes.windows(id.len()).position(|w| w == id);
    // Before it are the folder of the patient and `DICOM\`.
    let at = at.and_then(|at| at.checked_sub(b"DICOM\\P0000001".len()));
    let at = at.ok_or("the DICOMDIR does not name the fifth image")?;
    bytes[at..at + 6].copy_from_slice(b"..\\..\\");
    std::fs::write(&path, bytes).map_err(text)
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let folder = std::env::temp_dir().join(format!("viewer-media-{}", std::process::id()));
    let show = ShowTab::new("media", FeatureTab(Kind::Media, EXPORT), |app| {
        let rows: Vec<_> = (0..4).filter_map(|i| app.browser.row(i)).collect();
        let studies = rows.iter().filter(|r| r.patient_id != WITH_ROIS);
        let studies: Vec<_> = studies.map(|r| r.id).collect();
        if rows.len() != 4 || studies.len() != 3 {
            return Err("a study is missing".into());
        }
        Ok(Request::To(Kind::Media, Command::Export(studies)))
    });
    let mut steps: Vec<Box<dyn Step>> =
        vec![Box::new(show), Box::new(TearOff(1)), Box::new(Dock(1))];

    let target = folder.clone();
    steps.push(step(
        "export-choices",
        move |app| {
            std::fs::create_dir(&target).map_err(|e| e.kind().to_string())?;
            export(app, |page, _| {
                page.profile = MediaProfile::GeneralPurposeCd;
                page.name = "disc".into();
                page.picked(Purpose::Folder, &target);
                Ok(())
            })
        },
        ready,
    ));
    // The image with damaged pixels cannot be written without compression.
    steps.push(step("export-report", start, |app| written(app, [27, 1, 0])));

    steps.push(step(
        "zip-choices",
        |app| {
            export(app, |page, cx| {
                page.begin(cx);
                page.kind = Made::Zip;
                page.protect = true;
                page.passwords = ["only for this test", "only for this tent"].map(Into::into);
                page.profile = MediaProfile::KeepAll;
                page.start(cx);
                Ok(())
            })
        },
        |app| {
            let refused = export(app, |page, _| Ok(page.wrong.is_some()))?;
            Ok(refused && ready(app)?)
        },
    ));
    steps.push(step(
        "zip-report",
        |app| {
            export(app, |page, _| {
                page.passwords[1] = page.passwords[0].clone();
                Ok(())
            })?;
            start(app)
        },
        |app| {
            export(app, |page, _| match page.passwords.concat().is_empty() {
                true => Ok(()),
                false => Err("the password is still there".into()),
            })?;
            written(app, [28, 0, 0])
        },
    ));

    steps.push(step(
        "copies-choices",
        |app| {
            export(app, |page, cx| {
                page.begin(cx);
                page.kind = Made::Iso;
                page.deidentify = true;
                Ok(())
            })
        },
        ready,
    ));
    // The report is left out, and the screenshot has text burned in.
    steps.push(step("copies-to-look-at", start, |app| {
        if export(app, |page, _| Ok(page.may_finish() || page.finished))? {
            return Err("nobody has looked at the files".into());
        }
        written(app, [27, 1, 1])
    }));
    steps.push(step(
        "copies-finished",
        |app| {
            export(app, |page, cx| {
                page.looked = true;
                page.finish(cx);
                Ok(())
            })
        },
        |app| {
            export(app, |page, _| match (&page.wrong, page.result_path()) {
                (Some(why), _) => Err(why.clone()),
                (None, path) => Ok(path.is_some_and(|p| p.is_file())),
            })
        },
    ));

    steps.extend(with_rois(&folder));

    let exported = folder.join("disc");
    let tab = FeatureTab(Kind::Media, DISC);
    steps.push(step(
        "disc",
        move |app| {
            spoil(&exported)?;
            app.request(Request::To(
                Kind::Media,
                Command::ReadMedia(vec![exported.clone()]),
            ));
            Ok(())
        },
        move |app| {
            if app.feature_window(tab).is_none() {
                return Ok(false);
            }
            disc(app, |page, _| {
                let disc = page.disc().ok_or("the DICOMDIR cannot be read")?;
                match (disc.chosen(), disc.absent.len()) {
                    (25, 2) => Ok(true),
                    is => Err(format!("ticked, not there: {is:?}")),
                }
            })
        },
    ));
    // The folder that the disc is in.
    let (above, below) = (folder.clone(), FeatureTab(Kind::Media, DISC + 1));
    steps.push(step(
        "disc-one-level-below",
        move |app| {
            let read = Command::ReadMedia(vec![above.clone()]);
            app.request(Request::To(Kind::Media, read));
            Ok(())
        },
        move |app| Ok(app.feature_window(below).is_some()),
    ));
    steps.push(step(
        "disc-one-study",
        move |app| {
            app.request(Request::Close(below));
            disc(app, |page, _| {
                let disc = page.disc().ok_or("no disc")?;
                disc.tick_study(1);
                disc.unlisted = true;
                disc.count();
                Ok(())
            })
        },
        |app| {
            disc(app, |page, _| {
                Ok(page.disc().is_some_and(|d| d.chosen() > 0))
            })
        },
    ));
    steps.push(step(
        "disc-imported",
        |app| {
            app.report = None;
            disc(app, |page, cx| {
                page.import(cx);
                Ok(())
            })?;
            app.show_studies();
            Ok(())
        },
        move |app| {
            let Some(report) = &app.report else {
                return Ok(false);
            };
            // All of them are in the library since the start.
            let s = &report.summary;
            let is = (s.imported, s.duplicates, s.failed);
            let _ = std::fs::remove_dir_all(&folder);
            match app.feature_window(tab) {
                _ if is.0 + is.2 > 0 || is.1 == 0 => Err(format!("the import: {is:?}")),
                Some(_) => Err("the tab is still open".into()),
                None => Ok(true),
            }
        },
    ));
    steps
}

/// De-identified copies with the ROIs of this program and of Horos, and the texts in them.
fn with_rois(folder: &Path) -> Vec<Box<dyn Step>> {
    let choices = step(
        "rois-choices",
        |app| {
            let mut rows = (0..4).filter_map(|i| app.browser.row(i));
            let study = rows.find(|r| r.patient_id == WITH_ROIS);
            let study = study.ok_or("the study with ROIs is missing")?.id;
            export(app, |page, cx| {
                page.what = What::Studies(vec![study]);
                page.begin(cx);
                page.kind = Made::Folder;
                page.deidentify = true;
                page.rois.show = true;
                page.name = "rois".into();
                Ok(())
            })
        },
        |app| {
            if !ready(app)? {
                return Ok(false);
            }
            export(app, |page, _| {
                let found = page.rois.preview().ok_or("the ROIs are not known")?;
                let texts = found.texts.len();
                match (found.rois, texts, found.named, found.unreadable) {
                    (5, 4, 1, 0) => Ok(true),
                    is => Err(format!(
                        "ROIs, texts, that name somebody, unreadable: {is:?}"
                    )),
                }
            })
        },
    );
    // The list is shown, and nothing begins before it is confirmed.
    let unread = step(
        "rois-texts-not-confirmed",
        |app| {
            export(app, |page, cx| {
                page.rois.texts = true;
                page.start(cx);
                Ok(())
            })
        },
        |app| {
            export(app, |page, _| match &page.wrong {
                Some(why) if why.contains("confirm") && !page.is_running() => Ok(true),
                _ => Err("the export did not wait for the texts".into()),
            })
        },
    );
    let folder = folder.join("rois");
    let copied = step(
        "rois-report",
        |app| {
            export(app, |page, _| {
                page.rois.confirmed = true;
                Ok(())
            })?;
            start(app)
        },
        move |app| {
            if !written(app, [6, 0, 0])? || !export(app, |page, _| Ok(page.finished))? {
                return Ok(false);
            }
            check_rois(&folder).map(|()| true)
        },
    );
    vec![choices, unread, copied]
}

/// Looks into every file: the ROIs with their texts are there, and nothing names the patient.
fn check_rois(folder: &Path) -> Result<(), String> {
    let mut paths = vec![folder.to_owned()];
    let (mut reports, mut names) = (0, Vec::new());
    while let Some(path) = paths.pop() {
        let failed = |e: std::io::Error| e.kind().to_string();
        if path.is_dir() {
            let entries = path.read_dir().map_err(failed)?;
            paths.extend(entries.flatten().map(|e| e.path()));
            continue;
        }
        let bytes = std::fs::read(&path).map_err(failed)?;
        let small = bytes.to_ascii_lowercase();
        for word in ["example", "ex-7003", "19700203", "20260601", "streamtyped"] {
            if small.windows(word.len()).any(|w| w == word.as_bytes()) {
                return Err(format!("{word} is in the copies"));
            }
        }
        let Ok(report) = viewer_roi_store::read(bytes, &mut |_| None) else {
            continue;
        };
        if report.origin != Origin::Report {
            continue;
        }
        reports += 1;
        for loaded in report.images.into_iter().flat_map(|i| i.rois) {
            names.push(match loaded.roi.shape {
                Shape::Text { text, .. } => text,
                _ => loaded.roi.name,
            });
        }
    }
    names.sort();
    let expected = ["Lesion 1", "Vessel", "calcified\nor a clip", "triangle"];
    match reports == 2 && names == expected {
        true => Ok(()),
        false => Err(format!("{reports} reports with {names:?}")),
    }
}

fn start(app: &mut App) -> Result<(), String> {
    export(app, |page, cx| {
        page.start(cx);
        page.wrong.clone().map_or(Ok(()), Err)
    })
}
