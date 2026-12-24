//! Saves pictures on another thread, so that the windows are not held up by it.

use crate::prototype::save_png;
use crate::tasks::lock;
use eframe::egui::ColorImage;
use std::path::PathBuf;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Pictures that wait. Whoever makes more has to wait too, as each takes some megabytes.
const WAITING: usize = 16;

pub struct Writer {
    jobs: Option<SyncSender<(String, Arc<ColorImage>)>>,
    thread: Option<JoinHandle<()>>,
    /// The first one.
    error: Arc<Mutex<Option<String>>>,
}

impl Writer {
    pub fn start(dir: PathBuf) -> std::io::Result<Self> {
        let (jobs, waiting) = sync_channel::<(String, Arc<ColorImage>)>(WAITING);
        let error = Arc::<Mutex<Option<String>>>::default();
        let failed = Arc::clone(&error);
        let thread = std::thread::Builder::new().name("flow-writer".into());
        let thread = thread.spawn(move || {
            for (name, picture) in waiting {
                if let Err(e) = save_png(&dir.join(&name), &picture) {
                    lock(&failed).get_or_insert(format!("{name}: {e}"));
                }
            }
        })?;
        Ok(Self {
            jobs: Some(jobs),
            thread: Some(thread),
            error,
        })
    }

    pub fn save(&self, name: String, picture: Arc<ColorImage>) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send((name, picture));
        }
    }

    /// Of a picture that was to be saved before.
    pub fn check(&self) -> Result<(), String> {
        lock(&self.error).clone().map_or(Ok(()), Err)
    }

    /// Waits for the last picture. That can take a while, and calls `alive` as long as it does.
    pub fn finish(&mut self, alive: impl Fn()) -> Result<(), String> {
        self.jobs = None;
        while self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            alive();
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.thread.take().is_some_and(|t| t.join().is_err()) {
            return Err("a picture could not be saved".into());
        }
        self.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    #[test]
    fn all_pictures_are_there_at_the_end_or_it_fails() {
        let folder = tempfile::tempdir().unwrap();
        let picture = Arc::new(ColorImage::filled([300, 200], Color32::RED));
        let mut writer = Writer::start(folder.path().into()).unwrap();
        for i in 0..40 {
            writer.save(format!("{i}.png"), Arc::clone(&picture));
        }
        let times = std::cell::Cell::new(0);
        assert_eq!(writer.finish(|| times.set(times.get() + 1)), Ok(()));
        assert!(times.get() > 0, "the watch would end the program");
        for i in 0..40 {
            let file = std::fs::File::open(folder.path().join(format!("{i}.png"))).unwrap();
            let png = png::Decoder::new(std::io::BufReader::new(file));
            let mut png = png.read_info().unwrap();
            let mut bytes = vec![0; png.output_buffer_size().unwrap()];
            png.next_frame(&mut bytes).unwrap();
            assert_eq!(bytes[bytes.len() - 4..], [255, 0, 0, 255]);
        }

        let mut writer = Writer::start(folder.path().join("missing")).unwrap();
        writer.save("a.png".into(), picture);
        assert!(writer.finish(|| ()).unwrap_err().starts_with("a.png: "));
    }
}
