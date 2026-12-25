//! A path in a file: the dialog, reading and writing on another thread, and what is said about
//! it. The file itself is in `viewer-cpr`.

use super::curve::{Curve, sentence};
use crate::mpr::window::Window as Planes;
use crate::tasks::Tasks;
use crate::volume3d::{with_extension, write_beside};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::mpsc::{Receiver, channel};
use viewer_cpr::{EXTENSION, FileError, Fit, Images, MAX_FILE_BYTES, SavedPath};

/// What came from the thread. Nothing when the user has chosen no file.
type Answer = Option<Result<Done, String>>;

enum Done {
    Saved,
    /// With the images for which it was checked.
    Read(Box<SavedPath>, Fit, Images),
}

/// What is said about a file, until the path is changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Fine(String),
    /// The path is not from this series.
    Other(String),
    Failed(String),
}

#[derive(Default)]
pub struct Files {
    /// While a dialog is open, or a file is read or written.
    waiting: Option<Receiver<Answer>>,
}

impl Files {
    pub fn is_busy(&self) -> bool {
        self.waiting.is_some()
    }

    /// Asks for a file and saves the path as it is now.
    pub fn save(&mut self, curve: &mut Curve, planes: &Planes, tasks: &Tasks) {
        let result = contents(curve, planes).and_then(|bytes| {
            // No name of a patient is proposed, as Horos does.
            let dialog = dialog("Save the curved path").set_file_name(format!("path.{EXTENSION}"));
            let picked = Box::pin(dialog.save_file());
            self.start(picked, tasks, move |p| write(p, &bytes))
        });
        if let Err(e) = result {
            curve.said = Some(Said::Failed(format!("The path was not saved: {e}.")));
        }
    }

    pub fn open(&mut self, curve: &mut Curve, planes: &Planes, tasks: &Tasks) {
        let images = images(planes);
        let picked = Box::pin(dialog("Open a curved path").pick_file());
        if let Err(e) = self.start(picked, tasks, move |p| read(p, images)) {
            curve.said = Some(Said::Failed(format!("No path was opened: {e}.")));
        }
    }

    /// Without a dialog, for `--flow` and tests.
    pub fn save_to(&mut self, path: PathBuf, curve: &Curve, planes: &Planes) -> Result<(), String> {
        self.now(write(&path, &contents(curve, planes)?));
        Ok(())
    }

    /// Without a dialog, for `--flow` and tests.
    pub fn open_from(&mut self, path: &Path, planes: &Planes) {
        self.now(read(path, images(planes)));
    }

    fn now(&mut self, done: Result<Done, String>) {
        let (sender, answer) = channel();
        let _ = sender.send(Some(done));
        self.waiting = Some(answer);
    }

    fn start(
        &mut self,
        // Made on this thread, as macOS demands, and awaited on another one.
        picked: Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>,
        tasks: &Tasks,
        work: impl FnOnce(&Path) -> Result<Done, String> + Send + 'static,
    ) -> Result<(), String> {
        let (sender, answer) = channel();
        let ctx = tasks.bus.ctx().clone();
        tasks.detached("cpr-path-file", move |_| {
            let picked = pollster::block_on(picked);
            let _ = sender.send(picked.map(|f| work(f.path())));
            ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
        })?;
        self.waiting = Some(answer);
        Ok(())
    }

    pub fn logic(&mut self, curve: &mut Curve, planes: &mut Planes) {
        use std::sync::mpsc::TryRecvError;
        let answer = match self.waiting.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Err(TryRecvError::Disconnected)) => None,
            Some(Ok(answer)) => answer,
        };
        self.waiting = None;
        match answer {
            None => {}
            Some(Ok(Done::Saved)) => curve.said = Some(Said::Fine("The path is saved.".into())),
            Some(Ok(Done::Read(path, fit, checked))) => {
                if checked == images(planes) {
                    take(curve, planes, *path, fit);
                } else {
                    let text = "No path was opened: the window shows other images now.";
                    curve.said = Some(Said::Failed(text.into()));
                }
            }
            Some(Err(e)) => curve.said = Some(Said::Failed(sentence(&e))),
        }
    }
}

fn dialog(title: &str) -> rfd::AsyncFileDialog {
    let kind = "Path of a curved MPR";
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(kind, &[EXTENSION])
}

/// To which images a path on these planes belongs.
fn images(planes: &Planes) -> Images {
    let row = planes.study.as_ref().and_then(|s| s.series(planes.series));
    let volume = planes.scene().and_then(|s| s.base.volume.as_ref());
    let space = volume.map(|v| v.space());
    let (study, frame_of_reference) =
        space.map_or((None, None), |s| (s.study_uid, s.frame_of_reference_uid));
    Images {
        study,
        series: row.map_or(Vec::new(), |r| r.series_instance_uids.clone()),
        frame_of_reference,
    }
}

fn contents(curve: &Curve, planes: &Planes) -> Result<Vec<u8>, String> {
    viewer_cpr::write_path(&curve.to_file(), &images(planes)).map_err(|e| e.to_string())
}

fn write(path: &Path, bytes: &[u8]) -> Result<Done, String> {
    let done = with_extension(path, EXTENSION)
        .and_then(|path| write_beside(&path, |out| out.write_all(bytes)));
    done.map(|()| Done::Saved)
        .map_err(|e| format!("the path was not saved: {e}"))
}

fn read(path: &Path, images: Images) -> Result<Done, String> {
    let bytes = || -> Result<Vec<u8>, String> {
        let say = |e: std::io::Error| format!("the file cannot be read: {}", e.kind());
        // Something that is no file could be without end, or never answer.
        if !std::fs::metadata(path).map_err(say)?.is_file() {
            return Err(FileError::NotAPath.to_string());
        }
        let file = std::fs::File::open(path).map_err(say)?;
        let mut bytes = Vec::new();
        let read = file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes);
        read.map_err(say)?;
        Ok(bytes)
    };
    let read = bytes().and_then(|b| viewer_cpr::read_path(&b, &images).map_err(|e| e.to_string()));
    let (path, fit) = read.map_err(|e| format!("no path was opened: {e}"))?;
    Ok(Done::Read(Box::new(path), fit, images))
}

fn take(curve: &mut Curve, planes: &mut Planes, path: SavedPath, fit: Fit) {
    let Some(scene) = planes.scene_mut() else {
        return;
    };
    let count = path.points.len();
    let volume = scene.base.volume.as_ref();
    let outside = volume.map_or(0, |v| {
        let dims = v.grid().dims().map(f64::from);
        let is_outside = |p: &&viewer_types::Vec3| {
            let at = v.grid().to_voxel(**p);
            !(0..3).all(|i| (-0.5..=dims[i] - 0.5).contains(&at[i]))
        };
        path.points.iter().filter(is_outside).count()
    });
    if !curve.take_file(path) {
        return;
    }
    curve.select(scene, 0);
    let mut text = format!("The path with {count} points is opened.");
    if fit == Fit::SameSpace {
        text += " It was made on another series of this study, in the same space: check that it \
                 stays in the vessel.";
    }
    if outside > 0 {
        text += &format!(" {outside} of the points are outside of these images.");
    }
    curve.said = Some(if fit == Fit::SameSpace || outside > 0 {
        Said::Other(text)
    } else {
        Said::Fine(text)
    });
}
