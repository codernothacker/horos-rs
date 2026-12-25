//! A film in which the volume turns once around, as it is shown in the window, or of a flight:
//! as a file, or as a series of the study.
//!
//! Every picture is drawn by the window itself, one after the other, and taken over only when
//! it is full. So the film has what the window has, and never a draft.

use super::eye::Eye;
use super::fly::KeyState;
use super::gpu::{Gfx, Wanted};
use super::save::{About, Drawing, Pixels, Series};
use super::scene::Scene;
use crate::feature::Request;
use crate::movie::{Format, Output, Target, Trouble, encoder};
use crate::tasks::{Message, Services};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use viewer_dicom_core::DicomFile;
use viewer_flight::Key;
use viewer_library::{SeriesId, StudyId};

/// Pictures that wait for being written. Each holds textures.
const WAITING: usize = 2;

/// The choices, and the film that is being made.
pub struct Turning {
    /// Pictures of a whole turn.
    pub count: u32,
    pub seconds: f64,
    asking: Option<Receiver<Option<PathBuf>>>,
    format: Format,
    /// The question is about the flight.
    of_flight: bool,
    /// What needs no question.
    given: Option<(Goal, Route)>,
    film: Option<Film>,
    job: Option<Receiver<Result<String, Trouble>>>,
    pub said: Option<Result<String, String>>,
}

impl Default for Turning {
    fn default() -> Self {
        Self {
            count: 72,
            seconds: 6.0,
            asking: None,
            format: Format::default(),
            of_flight: false,
            given: None,
            film: None,
            job: None,
            said: None,
        }
    }
}

/// What changes from picture to picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Once around.
    Turn,
    /// Along the keys of Fly Thru.
    Flight,
}

/// Where the pictures go.
#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    File(PathBuf, Format),
    /// A new series beside the one that is shown.
    Study(StudyId, SeriesId),
}

/// Where the window looked from, and will again.
struct Before {
    eye: Eye,
    key: Box<Key<KeyState>>,
    frame: u32,
}

struct Film {
    route: Route,
    before: Before,
    /// The eye with the size of the first picture. A volume that fills the window would get
    /// another size from each side.
    held: Eye,
    count: u32,
    /// Pictures that were taken over.
    done: u32,
    /// None once all of them were.
    to: Option<SyncSender<Box<Drawing>>>,
    next: Option<Box<Drawing>>,
    /// The picture that was asked for last. If another one is wanted, the user has changed
    /// something.
    asked: Option<Wanted>,
    scale: f32,
    patient: Option<String>,
}

impl Turning {
    pub fn is_busy(&self) -> bool {
        self.film.is_some() || self.job.is_some()
    }

    /// The film begins with the next frame.
    pub fn give(&mut self, film: (Goal, Route)) {
        self.given = Some(film);
    }

    /// Pictures that are done, and all.
    pub fn progress(&self) -> Option<[u32; 2]> {
        self.film.as_ref().map(|f| [f.done, f.count])
    }
}

impl Scene {
    /// Asks for a file, or for a folder where films cannot be written.
    pub fn ask_for_film(&mut self, route: Route, services: &Services) -> Result<(), String> {
        let turning = &mut self.turning;
        turning.of_flight = route == Route::Flight;
        let (title, name) = match route {
            Route::Turn => ("Save the turning picture", "3d-turning.mp4"),
            Route::Flight => ("Save the flight", "fly-thru.mp4"),
        };
        turning.format = match encoder() {
            Ok(()) => Format::Mp4,
            Err(_) => Format::Png,
        };
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new();
        let dialog: Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>> =
            match turning.format {
                Format::Mp4 => Box::pin(
                    dialog
                        .set_title(title)
                        .add_filter("MP4", &["mp4"])
                        .set_file_name(name)
                        .save_file(),
                ),
                _ => Box::pin(
                    dialog
                        .set_title("No MP4 on this computer: where to make a folder for the images")
                        .pick_folder(),
                ),
            };
        let (sender, answer) = channel();
        let wake = Arc::clone(&self.wake);
        services.tasks.detached("3d-film-dialog", move |_| {
            let _ = sender.send(pollster::block_on(dialog).map(|f| f.path().to_owned()));
            wake();
        })?;
        turning.asking = Some(answer);
        turning.said = None;
        Ok(())
    }

    /// The file that the user has chosen, once.
    pub fn film_file(&mut self) -> Option<(Goal, Route)> {
        if let Some(given) = self.turning.given.take() {
            return Some(given);
        }
        let picked = self.turning.asking.as_ref()?.try_recv();
        if picked == Err(TryRecvError::Empty) {
            return None;
        }
        self.turning.asking = None;
        let route = match self.turning.of_flight {
            true => Route::Flight,
            false => Route::Turn,
        };
        let goal = Goal::File(picked.ok()??, self.turning.format);
        Some((goal, route))
    }

    /// Begins to turn or to fly. The names are written into the pictures when they are given.
    pub fn film(
        &mut self,
        (goal, route): (Goal, Route),
        scale: f32,
        patient: Option<&str>,
        gfx: &Arc<Gfx>,
        services: &Services,
    ) -> Result<(), String> {
        if self.turning.is_busy() {
            return Err("A movie is being made already.".into());
        }
        let goal = match goal {
            Goal::File(to, Format::Mp4) => {
                Goal::File(super::save::with_extension(&to, "mp4")?, Format::Mp4)
            }
            goal => goal,
        };
        let turn = self.turning.count.clamp(2, 720);
        let (count, rate) = match route {
            Route::Turn => (
                turn,
                f64::from(turn) / self.turning.seconds.clamp(1.0, 60.0),
            ),
            Route::Flight => (self.fly.flight.count(), self.fly.rate.clamp(0.5, 60.0)),
        };
        if count == 0 {
            return Err("A flight needs two key positions.".into());
        }
        self.fly.stop();
        let (sender, drawings) = sync_channel::<Box<Drawing>>(WAITING);
        let (done, job) = channel();
        let (gfx, wake) = (Arc::clone(gfx), Arc::clone(&self.wake));
        let library = services.library.clone();
        services.tasks.detached("3d-film", move |bus| {
            // The window gives no more of them when it was stopped.
            let next = || -> Result<(Pixels, About), Trouble> {
                let drawing = drawings.recv().map_err(|_| Trouble::Stopped)?;
                let pixels = drawing.pixels(&gfx);
                let pixels = pixels.map_err(|e| Trouble::Failed(e.to_string()))?;
                wake();
                Ok((pixels, drawing.about.clone()))
            };
            let result = match &goal {
                Goal::File(to, format) => {
                    let target = Target {
                        format: *format,
                        to,
                        names: &crate::movie::Names::Movie,
                        replace: to.exists(),
                        library: library.root(),
                    };
                    let write = || -> Result<String, Trouble> {
                        let mut output = None;
                        for _ in 0..count {
                            let Pixels { rgb, size } = even(next()?.0);
                            let output = match &mut output {
                                Some(output) => output,
                                None => output.insert(Output::create(&target, size, rate)?),
                            };
                            output.picture(rgb, size)?;
                        }
                        output.ok_or(Trouble::Stopped)?.finish()?;
                        Ok("The movie is saved.".into())
                    };
                    write()
                }
                Goal::Study(study, series) => {
                    let write = || -> Result<String, Trouble> {
                        let failed = |e: String| Trouble::Failed(e);
                        let files = library.series_files(*series);
                        let files = files.map_err(|e| failed(e.to_string()))?;
                        let file = files.iter().find(|f| f.has_pixels);
                        let file = file.ok_or(failed("the files of the series are gone".into()))?;
                        let source = DicomFile::open(&file.path);
                        let source = source.map_err(|e| failed(e.to_string()))?;
                        let mut made = Series::new(&library, "Fly Thru").map_err(failed)?;
                        for _ in 0..count {
                            let (pixels, about) = next()?;
                            made.add(&source, &pixels, &about).map_err(failed)?;
                        }
                        // Not before all of them are there, so that no part of a flight can be
                        // taken for the whole.
                        made.take_in(&library, file.study).map_err(failed)?;
                        Ok("The flight is in the study, in the series \"Fly Thru\".".into())
                    };
                    let result = write();
                    bus.send(Message::Request(Request::LibraryChanged));
                    bus.send(Message::Request(Request::StudyChanged(*study)));
                    result
                }
            };
            drop(drawings);
            let _ = done.send(result);
            wake();
        })?;
        self.turning.film = Some(Film {
            route,
            before: Before {
                eye: self.eye,
                key: Box::new(self.key()),
                frame: self.fly.frame,
            },
            held: self.eye,
            count,
            done: 0,
            to: Some(sender),
            next: None,
            asked: None,
            scale,
            patient: patient.map(str::to_owned),
        });
        if route == Route::Flight {
            self.go_to_frame(0);
        }
        (self.turning.job, self.turning.said) = (Some(job), None);
        Ok(())
    }

    /// As it was before the film.
    fn go_back(&mut self, before: &Before, route: Route) {
        if route == Route::Flight {
            self.show_key(&before.key.pose, &before.key.state);
            self.fly.frame = before.frame;
        }
        self.eye = before.eye;
    }

    pub fn stop_film(&mut self) {
        if let Some(film) = self.turning.film.take() {
            self.go_back(&film.before, film.route);
        }
    }

    /// Before each frame: takes over the picture that is full, and turns on.
    pub fn film_logic(&mut self, gfx: &Arc<Gfx>) {
        if let Some(result) = self.turning.job.as_ref().map(Receiver::try_recv)
            && result.as_ref().err() != Some(&TryRecvError::Empty)
        {
            self.turning.job = None;
            self.stop_film();
            let changed = matches!(self.turning.said, Some(Err(_)));
            if !changed {
                self.turning.said = Some(match result {
                    Ok(Ok(said)) => Ok(said),
                    Ok(Err(e @ Trouble::Stopped)) => Ok(e.to_string()),
                    Ok(Err(e)) => Err(format!("The movie is not saved: {e}.")),
                    Err(_) => Err("The movie could not be saved.".into()),
                });
            }
            return;
        }
        let Some(mut film) = self.turning.film.take() else {
            return;
        };
        let drawing = film.next.take().or_else(|| {
            let full = film.done < film.count && self.is_full();
            let patient = film.patient.as_deref();
            let drawing = || self.drawing(gfx, film.scale, patient);
            full.then(drawing).flatten().map(Box::new)
        });
        if let Some(drawing) = drawing {
            // The first picture is as the window was.
            let now = self.wanted(gfx);
            let same = now.is_some() && (film.done == 0 || film.asked == now);
            if !same {
                // What the user has done stays.
                if film.route == Route::Turn {
                    self.eye = film.before.eye;
                }
                let why = "The movie is not saved, because the picture was changed meanwhile.";
                self.turning.said = Some(Err(why.into()));
                return;
            }
            if film.done == 0
                && let Some(now) = &now
            {
                film.held.hold(&self.body, now.size);
            }
            match film.to.as_ref().map(|to| to.try_send(drawing)) {
                Some(Ok(())) => {
                    film.done += 1;
                    if film.done == film.count {
                        self.go_back(&film.before, film.route);
                        film.to = None;
                    } else {
                        match film.route {
                            Route::Turn => {
                                let part = f64::from(film.done) / f64::from(film.count);
                                self.eye = film.held;
                                self.eye.turn_by(part * std::f64::consts::TAU, &self.body);
                            }
                            Route::Flight => self.go_to_frame(film.done),
                        }
                        film.asked = self.wanted(gfx);
                    }
                }
                // The writer wakes this window when it has room.
                Some(Err(TrySendError::Full(drawing))) => film.next = Some(drawing),
                // It says itself why it has ended.
                Some(Err(TrySendError::Disconnected(_))) | None => {}
            }
        }
        self.turning.film = Some(film);
    }
}

/// Without the last row or column if their number is odd, which films cannot have.
fn even(pixels: Pixels) -> Pixels {
    let [width, height] = pixels.size;
    let size = [width & !1, height & !1];
    if size == pixels.size {
        return pixels;
    }
    let rows = pixels.rgb.chunks_exact(width as usize * 3);
    let rows = rows.take(size[1] as usize);
    let rgb = rows.flat_map(|r| &r[..size[0] as usize * 3]).copied();
    Pixels {
        rgb: rgb.collect(),
        size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn odd_sides_lose_their_last_line() {
        let rgb = (0..3 * 3 * 3).collect();
        let small = even(Pixels { rgb, size: [3, 3] });
        assert_eq!(small.size, [2, 2]);
        assert_eq!(small.rgb, [0, 1, 2, 3, 4, 5, 9, 10, 11, 12, 13, 14]);
    }
}
