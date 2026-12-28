//! Fly Thru: key positions of the eye and what is flown between them, and the way through a
//! hollow organ from one point to another. No widgets.

use super::crop::Crop;
use super::curve::Curve;
use super::endo;
use super::key_pictures::KeyPictures;
use super::scene::{Mode, Scene};
use crate::mpr::look::SavedLook;
use crate::tasks::Services;
use eframe::egui::{self, ViewportId};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};
use viewer_flight::file::{self, Kind, Place};
use viewer_flight::{Between, Flight, Key, Pose, Step, Tube, TubeError, Way, find};
use viewer_render::CropBox;
use viewer_types::Vec3;

const EXTENSION: &str = "flight";
/// Points of the line that shows the way in the planes.
const LINE: usize = 300;

/// What a picture has beside the place of the eye. What the scissor has hidden belongs to the
/// window and not to a key, as in Horos.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyState {
    pub(super) perspective: bool,
    pub(super) mode: Mode,
    pub(super) look: SavedLook,
    pub(super) curve: Curve,
    crop: Crop,
}

impl Between for KeyState {
    fn between(around: [&Self; 4], step: &Step) -> Self {
        let number = |all: [f64; 4]| step.number(all);
        let now = step.choice(around[1], around[2]);
        Self {
            look: SavedLook::between(around.map(|s| &s.look), &now.look, number),
            curve: Curve::between(around.map(|s| &s.curve), &now.curve, number),
            crop: Crop::between(around.map(|s| &s.crop), number),
            ..*now
        }
    }
}

impl KeyState {
    /// `None` when it hides nothing.
    pub(super) fn crop_box(&self, whole: &CropBox) -> Option<CropBox> {
        self.crop.hides().then(|| self.crop.of(whole))
    }

    fn is_usable(&self) -> bool {
        self.look.is_usable() && self.curve.is_usable() && self.crop.is_usable()
    }
}

/// Moves a key one place on, or back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Up,
    Down,
}

type Found = Result<(Tube, Vec<Pose>), TubeError>;

/// A search for a way. It ends when nobody waits for it.
struct Finding {
    cancel: Arc<AtomicBool>,
    answer: Receiver<Found>,
}

impl Drop for Finding {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

enum Filed {
    Saved,
    /// And whether it was made for this volume.
    Opened(Box<Flight<KeyState>>, bool),
}

/// The flight of a window, and the choices for it.
pub struct Fly {
    pub flight: Flight<KeyState>,
    /// The image that was shown last.
    pub frame: u32,
    pub chosen: Option<usize>,
    /// Images in a second, for playing and for films.
    pub rate: f64,
    /// Since when the present image is there.
    playing: Option<Instant>,
    /// Where a way through an organ begins and ends.
    pub ends: [Option<Vec3>; 2],
    /// The next click in a plane sets this one.
    pub placing: Option<usize>,
    /// Looks to where it came from.
    pub back: bool,
    /// The middle of the organ, for the planes.
    pub line: Vec<Vec3>,
    /// Its length in mm.
    pub length: Option<f64>,
    finding: Option<Finding>,
    files: Option<Receiver<Option<Result<Filed, String>>>>,
    pub said: Option<Result<String, String>>,
    /// Of the key positions.
    pub small: KeyPictures,
}

impl Default for Fly {
    fn default() -> Self {
        Self {
            flight: Flight::default(),
            frame: 0,
            chosen: None,
            rate: 10.0,
            playing: None,
            ends: [None; 2],
            placing: None,
            back: false,
            line: Vec::new(),
            length: None,
            finding: None,
            files: None,
            said: None,
            small: KeyPictures::default(),
        }
    }
}

impl Fly {
    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    pub fn stop(&mut self) {
        self.playing = None;
    }

    /// Of a usual screen, that each image is there while it plays, or 1.
    pub fn frames(&self) -> u32 {
        match self.playing {
            Some(_) => (60.0 / self.rate.clamp(0.5, 60.0)) as u32,
            None => 1,
        }
    }

    pub fn is_finding(&self) -> bool {
        self.finding.is_some()
    }

    pub fn stop_finding(&mut self) {
        self.finding = None;
    }

    pub fn is_busy(&self) -> bool {
        self.is_playing() || self.is_finding()
    }

    fn take(&mut self, flight: Flight<KeyState>) {
        self.playing = None;
        self.flight = flight;
        self.frame = 0;
        self.chosen = (!self.flight.keys.is_empty()).then_some(0);
    }

    /// All keys go. The choices stay.
    pub fn reset(&mut self) {
        self.playing = None;
        self.flight.keys.clear();
        (self.chosen, self.frame) = (None, 0);
        (self.line, self.length) = (Vec::new(), None);
        self.said = None;
    }

    pub fn remove(&mut self) {
        let Some(i) = self.chosen.filter(|i| *i < self.flight.keys.len()) else {
            return;
        };
        self.playing = None;
        self.flight.keys.remove(i);
        let last = self.flight.keys.len().checked_sub(1);
        self.chosen = last.map(|last| i.min(last));
        self.frame = self.chosen.map_or(0, |i| self.flight.frame_of(i));
    }

    pub fn shift(&mut self, to: Shift) {
        let Some(i) = self.chosen else {
            return;
        };
        let other = match to {
            Shift::Up => i.checked_sub(1),
            Shift::Down => Some(i + 1),
        };
        let keys = &mut self.flight.keys;
        if let Some(other) = other.filter(|o| i.max(*o) < keys.len()) {
            self.playing = None;
            keys.swap(i, other);
            self.chosen = Some(other);
            self.frame = self.flight.frame_of(other);
        }
    }
}

impl Scene {
    pub fn kind(&self) -> Kind {
        match self.endo {
            Some(_) => Kind::Inside,
            None => Kind::Outside,
        }
    }

    /// What is wanted now, as a key.
    pub fn key(&self) -> Key<KeyState> {
        Key {
            pose: match &self.endo {
                Some(endo) => endo.pose,
                None => self.eye.pose(&self.body, self.size()),
            },
            state: KeyState {
                perspective: self.eye.perspective,
                mode: self.mode,
                look: self.look.save(),
                curve: self.curve.clone(),
                crop: self.crop,
            },
        }
    }

    pub fn show_key(&mut self, pose: &Pose, state: &KeyState) {
        match &mut self.endo {
            Some(endo) => endo.pose = *pose,
            None => self.eye.set_pose(pose),
        }
        self.eye.perspective = state.perspective || self.stereo.is_on();
        self.mode = state.mode;
        // Inside, only the planes have this window. It stays as the user has set it there.
        if self.endo.is_none() || state.mode != Mode::Volume {
            self.look.restore(&state.look);
        }
        if self.curve != state.curve {
            self.curve = state.curve.clone();
            self.chosen = None;
        }
        self.crop = state.crop;
        if state.crop.on {
            self.set_crop(true);
        }
    }

    /// After the chosen key, or as the last one.
    pub fn add_key(&mut self) {
        let key = self.key();
        let fly = &mut self.fly;
        if fly.flight.keys.len() >= viewer_flight::MAX_KEYS {
            fly.said = Some(Err("There are too many key positions.".into()));
            return;
        }
        fly.stop();
        let at = fly.chosen.map_or(fly.flight.keys.len(), |i| i + 1);
        let at = at.min(fly.flight.keys.len());
        fly.flight.keys.insert(at, key);
        fly.chosen = Some(at);
        fly.frame = fly.flight.frame_of(at);
    }

    pub fn replace_key(&mut self) {
        let key = self.key();
        self.fly.stop();
        if let Some(i) = self.fly.chosen
            && let Some(old) = self.fly.flight.keys.get_mut(i)
        {
            *old = key;
        }
    }

    pub fn go_to_key(&mut self, i: usize) {
        let Some(key) = self.fly.flight.keys.get(i).cloned() else {
            return;
        };
        self.fly.stop();
        self.fly.chosen = Some(i);
        self.fly.frame = self.fly.flight.frame_of(i);
        self.show_key(&key.pose, &key.state);
    }

    /// Shows an image of the flight.
    pub fn go_to_frame(&mut self, frame: u32) {
        let Some((pose, state)) = self.fly.flight.at(frame) else {
            return;
        };
        self.fly.frame = frame.min(self.fly.flight.count().saturating_sub(1));
        let keys = 0..self.fly.flight.keys.len();
        let key = keys
            .rev()
            .find(|k| self.fly.flight.frame_of(*k) <= self.fly.frame);
        self.fly.chosen = key;
        self.show_key(&pose, &state);
    }

    /// From the present image on, or from the first when it is the last.
    pub fn play(&mut self) {
        let count = self.fly.flight.count();
        if count == 0 || self.turning.is_busy() {
            return;
        }
        let frame = self.fly.frame;
        self.go_to_frame(if frame + 1 >= count { 0 } else { frame });
        self.fly.playing = Some(Instant::now());
    }

    /// Before each picture: the next image, when the one before was seen for long enough. A slow
    /// adapter shows all of them, only slower.
    pub fn fly_on(&mut self, ctx: &egui::Context) {
        let Some(since) = self.fly.playing else {
            return;
        };
        if self.turning.is_busy() || self.grab.is_some() {
            self.fly.stop();
            return;
        }
        let gap = Duration::from_secs_f64(1.0 / self.fly.rate.clamp(0.5, 60.0));
        let left = gap.saturating_sub(since.elapsed());
        if !left.is_zero() {
            ctx.request_repaint_after_for(left, ViewportId::ROOT);
            return;
        }
        // While it is on its way there are frames for it.
        if self.on_gpu.is_some() && !self.is_present() {
            return;
        }
        let next = self.fly.frame + 1;
        let next = match next < self.fly.flight.count() {
            true => next,
            false if self.fly.flight.closed => 0,
            false => {
                self.fly.stop();
                return;
            }
        };
        self.go_to_frame(next);
        // A frame of the window is always a bit late. That must not add up.
        let due = since + gap;
        let is_late = due.elapsed() > gap / 2;
        self.fly.playing = Some(if is_late { Instant::now() } else { due });
        ctx.request_repaint_after_for(gap, ViewportId::ROOT);
    }

    // The way through an organ

    /// Looks for the way between the two points, on a thread.
    pub fn find_way(&mut self) {
        let (Some(endo), [Some(from), Some(to)]) = (self.endo, self.fly.ends) else {
            return;
        };
        let cancel = Arc::<AtomicBool>::default();
        let (sender, answer) = channel();
        let (volume, wake) = (Arc::clone(&self.volume), Arc::clone(&self.wake));
        let stop = Arc::clone(&cancel);
        let way = Way {
            back: self.fly.back,
            angle: endo.pose.size,
        };
        let work = move || -> Found {
            let volume = volume.volume();
            let cancelled = || stop.load(Ordering::Relaxed);
            let tube = find(volume, [from, to], endo.fill, &cancelled)?;
            let poses = tube.poses(volume, &way)?;
            Ok((tube, poses))
        };
        let started = std::thread::Builder::new()
            .name("3d-centreline".into())
            .spawn(move || {
                let _ = sender.send(work());
                wake();
            });
        self.fly.stop();
        self.fly.said = None;
        match started {
            Ok(_) => self.fly.finding = Some(Finding { cancel, answer }),
            Err(e) => {
                let why = format!("The way cannot be looked for: {}.", e.kind());
                self.fly.said = Some(Err(why));
            }
        }
    }

    fn way_found(&mut self, found: Found) {
        let (tube, poses) = match found {
            Ok(found) => found,
            Err(TubeError::Cancelled) => return,
            Err(e) => {
                let more = match e {
                    TubeError::NotInside(_) | TubeError::NotConnected | TubeError::LeavesLumen => {
                        " Set the points again, or set key positions by hand."
                    }
                    _ => "",
                };
                self.fly.said = Some(Err(format!("No way was found: {e}.{more}")));
                return;
            }
        };
        let state = self.key().state;
        let keys: Vec<_> = poses
            .into_iter()
            .map(|pose| Key {
                pose,
                state: state.clone(),
            })
            .collect();
        let long = tube.length();
        let part = |i: usize| tube.path.at(long * i as f64 / (LINE - 1) as f64).point;
        self.fly.line = (0..LINE).map(part).collect();
        self.fly.length = Some(long);
        // An image for each millimetre.
        let frames = (long.round() as u32).clamp(50, 1000).max(keys.len() as u32);
        self.fly.take(Flight {
            keys,
            smooth: true,
            closed: false,
            frames,
        });
        self.go_to_frame(0);
        let said = "The way was found by the program. Check it in the planes.";
        self.fly.said = Some(Ok(said.into()));
    }

    // Files

    /// Asks for a file and writes the flight into it.
    pub fn save_flight(&mut self, services: &Services) -> Result<(), String> {
        let place = Place::of(self.volume.grid());
        let bytes = file::write(&self.fly.flight, self.kind(), place);
        let bytes = bytes.map_err(|e| e.to_string())?;
        let name = match self.kind() {
            Kind::Inside => "endoscopy.flight",
            Kind::Outside => "fly-thru.flight",
        };
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save the path")
            .add_filter("Paths of Fly Thru", &[EXTENSION])
            .set_file_name(name)
            .save_file();
        self.with_file(services, Box::pin(dialog), move |path| {
            write(path, &bytes)?;
            Ok(Filed::Saved)
        })
    }

    pub fn open_flight(&mut self, services: &Services) -> Result<(), String> {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Open a path")
            .add_filter("Paths of Fly Thru", &[EXTENSION])
            .pick_file();
        let read = self.reader();
        self.with_file(services, Box::pin(dialog), read)
    }

    fn reader(&self) -> impl FnOnce(&Path) -> Result<Filed, String> + Send + use<> + 'static {
        let place = Place::of(self.volume.grid());
        let (kind, body) = (self.kind(), self.body);
        move |path| {
            let failed = |e: std::io::Error| format!("the file cannot be read: {}", e.kind());
            let size = std::fs::metadata(path).map_err(failed)?.len();
            if size > file::MAX_BYTES {
                return Err(file::FileError::TooLarge.to_string());
            }
            let bytes = std::fs::read(path).map_err(failed)?;
            let usable = |pose: &Pose, state: &KeyState| {
                let there = match kind {
                    Kind::Inside => endo::is_usable(pose, &body),
                    Kind::Outside => super::eye::is_usable(pose, &body),
                };
                there && state.is_usable()
            };
            let read = file::read(&bytes, kind, place, usable);
            let (flight, same) = read.map_err(|e| e.to_string())?;
            Ok(Filed::Opened(Box::new(flight), same))
        }
    }

    /// Without a question, for tests and `--flow`.
    pub fn flight_to(&mut self, path: &Path) -> Result<(), String> {
        let place = Place::of(self.volume.grid());
        let bytes = file::write(&self.fly.flight, self.kind(), place);
        write(path, &bytes.map_err(|e| e.to_string())?)
    }

    pub fn flight_from(&mut self, path: &Path) -> Result<(), String> {
        let filed = self.reader()(path)?;
        self.filed(filed);
        Ok(())
    }

    fn with_file(
        &mut self,
        services: &Services,
        dialog: std::pin::Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>,
        work: impl FnOnce(&Path) -> Result<Filed, String> + Send + 'static,
    ) -> Result<(), String> {
        let (sender, answer) = channel();
        let wake = Arc::clone(&self.wake);
        services.tasks.detached("3d-path-file", move |_| {
            let picked: Option<PathBuf> = pollster::block_on(dialog).map(|f| f.path().to_owned());
            let _ = sender.send(picked.map(|path| work(&path)));
            wake();
        })?;
        self.fly.files = Some(answer);
        self.fly.said = None;
        Ok(())
    }

    fn filed(&mut self, filed: Filed) {
        self.fly.said = Some(Ok(match filed {
            Filed::Saved => "The path is saved.".into(),
            Filed::Opened(flight, same) => {
                self.fly.reset();
                self.fly.take(*flight);
                self.go_to_frame(0);
                if same {
                    "The path is open.".into()
                } else {
                    self.fly.said = Some(Err(
                        "This path was made for another volume. It may lead to other places."
                            .into(),
                    ));
                    return;
                }
            }
        }));
    }

    /// Before each frame: what other threads have found.
    pub fn fly_logic(&mut self) {
        if let Some(found) = self.fly.finding.as_ref().map(|f| f.answer.try_recv())
            && found.as_ref().err() != Some(&TryRecvError::Empty)
        {
            self.fly.finding = None;
            match found {
                Ok(found) => self.way_found(found),
                Err(_) => self.fly.said = Some(Err("The search for a way has failed.".into())),
            }
        }
        if let Some(answer) = self.fly.files.as_ref().map(Receiver::try_recv)
            && answer.as_ref().err() != Some(&TryRecvError::Empty)
        {
            self.fly.files = None;
            match answer {
                Ok(Some(Ok(filed))) => self.filed(filed),
                Ok(Some(Err(e))) => self.fly.said = Some(Err(format!("The path file: {e}."))),
                Ok(None) | Err(_) => {}
            }
        }
    }

    pub fn save_fly(&self) -> SavedFly {
        SavedFly {
            flight: self.fly.flight.clone(),
            rate: self.fly.rate,
            ends: self.fly.ends,
        }
    }

    /// What is not usable stays as at the start. After the kind of the window is known.
    pub fn restore_fly(&mut self, saved: &SavedFly) {
        let (kind, body) = (self.kind(), self.body);
        let usable = |pose: &Pose, state: &KeyState| {
            state.is_usable()
                && match kind {
                    Kind::Inside => endo::is_usable(pose, &body),
                    Kind::Outside => super::eye::is_usable(pose, &body),
                }
        };
        if saved.flight.is_usable(usable) {
            self.fly.take(saved.flight.clone());
        }
        if (0.5..=60.0).contains(&saved.rate) {
            self.fly.rate = saved.rate;
        }
        let finite = |p: &Vec3| p.iter().all(|v| v.is_finite());
        self.fly.ends = saved.ends.map(|p| p.filter(finite));
    }
}

/// For a new start of the program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedFly {
    flight: Flight<KeyState>,
    rate: f64,
    ends: [Option<Vec3>; 2],
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let path = super::save::with_extension(path, EXTENSION)?;
    super::save::write_beside(&path, |out| out.write_all(bytes))
}
