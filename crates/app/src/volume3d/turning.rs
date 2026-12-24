//! A film in which the volume turns once around, as it is shown in the window.
//!
//! Every picture is drawn by the window itself, one after the other, and taken over only when
//! it is full. So the film has what the window has, and never a draft.

use super::eye::Eye;
use super::gpu::{Gfx, Wanted};
use super::save::{Drawing, Pixels};
use super::scene::Scene;
use crate::movie::{Format, Output, Target, Trouble, encoder};
use crate::tasks::Services;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, channel, sync_channel};

/// Pictures that wait for being written. Each holds textures.
const WAITING: usize = 2;

/// The choices, and the film that is being made.
pub struct Turning {
    /// Pictures of a whole turn.
    pub count: u32,
    pub seconds: f64,
    asking: Option<Receiver<Option<PathBuf>>>,
    format: Format,
    film: Option<Film>,
    job: Option<Receiver<Result<PathBuf, Trouble>>>,
    pub said: Option<Result<String, String>>,
}

impl Default for Turning {
    fn default() -> Self {
        Self {
            count: 72,
            seconds: 6.0,
            asking: None,
            format: Format::default(),
            film: None,
            job: None,
            said: None,
        }
    }
}

struct Film {
    /// Where the window looked from, and will again.
    eye: Eye,
    /// The same, with the size of the first picture. A volume that fills the window would get
    /// another size from each side.
    held: Eye,
    count: u32,
    /// Pictures that were taken over.
    done: u32,
    /// None once all of them were.
    to: Option<SyncSender<Box<Drawing>>>,
    next: Option<Box<Drawing>>,
    /// All pictures are made like the first one.
    first: Option<Wanted>,
    scale: f32,
    patient: Option<String>,
}

impl Turning {
    pub fn is_busy(&self) -> bool {
        self.film.is_some() || self.job.is_some()
    }

    /// Pictures that are done, and all.
    pub fn progress(&self) -> Option<[u32; 2]> {
        self.film.as_ref().map(|f| [f.done, f.count])
    }
}

impl Scene {
    /// Asks for a file, or for a folder where films cannot be written.
    pub fn ask_for_film(&mut self, services: &Services) -> Result<(), String> {
        let turning = &mut self.turning;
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
                        .set_title("Save the turning picture")
                        .add_filter("MP4", &["mp4"])
                        .set_file_name("3d-turning.mp4")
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
    pub fn film_file(&mut self) -> Option<(PathBuf, Format)> {
        let picked = self.turning.asking.as_ref()?.try_recv();
        if picked == Err(TryRecvError::Empty) {
            return None;
        }
        self.turning.asking = None;
        Some((picked.ok()??, self.turning.format))
    }

    /// Begins to turn. The names are written into the pictures when they are given.
    pub fn film(
        &mut self,
        to: PathBuf,
        format: Format,
        scale: f32,
        patient: Option<&str>,
        gfx: &Arc<Gfx>,
        services: &Services,
    ) -> Result<(), String> {
        if self.turning.is_busy() {
            return Err("A movie is being made already.".into());
        }
        let to = match format {
            Format::Mp4 => super::save::with_extension(&to, "mp4")?,
            _ => to,
        };
        let count = self.turning.count.clamp(2, 720);
        let rate = f64::from(count) / self.turning.seconds.clamp(1.0, 60.0);
        let (sender, drawings) = sync_channel::<Box<Drawing>>(WAITING);
        let (done, job) = channel();
        let (gfx, wake) = (Arc::clone(gfx), Arc::clone(&self.wake));
        let library = services.library.clone();
        services.tasks.detached("3d-film", move |_| {
            let target = Target {
                format,
                to: &to,
                names: &crate::movie::Names::Movie,
                replace: to.exists(),
                library: library.root(),
            };
            let write = || -> Result<PathBuf, Trouble> {
                let mut output = None;
                for _ in 0..count {
                    // The window gives no more of them when it was stopped.
                    let drawing = drawings.recv().map_err(|_| Trouble::Stopped)?;
                    let pixels = drawing.pixels(&gfx);
                    let pixels = pixels.map_err(|e| Trouble::Failed(e.to_string()))?;
                    let Pixels { rgb, size } = even(pixels);
                    let output = match &mut output {
                        Some(output) => output,
                        None => output.insert(Output::create(&target, size, rate)?),
                    };
                    output.picture(rgb, size)?;
                    wake();
                }
                output.ok_or(Trouble::Stopped)?.finish()
            };
            let result = write();
            drop(drawings);
            let _ = done.send(result);
            wake();
        })?;
        self.turning.film = Some(Film {
            eye: self.eye,
            held: self.eye,
            count,
            done: 0,
            to: Some(sender),
            next: None,
            first: None,
            scale,
            patient: patient.map(str::to_owned),
        });
        (self.turning.job, self.turning.said) = (Some(job), None);
        Ok(())
    }

    pub fn stop_film(&mut self) {
        if let Some(film) = self.turning.film.take() {
            self.eye = film.eye;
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
                    Ok(Ok(_)) => Ok("The movie is saved.".into()),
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
            let now = self
                .wanted(gfx)
                .filter(|_| film.first.is_some() || film.done == 0);
            let same = match (&film.first, now) {
                (Some(first), Some(now)) => {
                    let camera = now.camera;
                    // Only the direction may be another one.
                    let field = (camera.field, camera.focus, camera.projection)
                        == (
                            first.camera.field,
                            first.camera.focus,
                            first.camera.projection,
                        );
                    let camera = first.camera;
                    field && Wanted { camera, ..now } == *first
                }
                (None, Some(now)) => {
                    film.held.hold(&self.body, now.size);
                    film.first = Some(now);
                    true
                }
                _ => false,
            };
            if !same {
                self.eye = film.eye;
                let why = "The movie is not saved, because the picture was changed meanwhile.";
                self.turning.said = Some(Err(why.into()));
                return;
            }
            match film.to.as_ref().map(|to| to.try_send(drawing)) {
                Some(Ok(())) => {
                    film.done += 1;
                    let part = f64::from(film.done) / f64::from(film.count);
                    self.eye = film.held;
                    self.eye.turn_by(part * std::f64::consts::TAU, &self.body);
                    if film.done == film.count {
                        self.eye = film.eye;
                        film.to = None;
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
