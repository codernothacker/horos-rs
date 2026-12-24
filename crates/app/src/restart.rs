//! What happens when the graphics device is lost: a driver was reset or updated, or a
//! graphics card removed.
//!
//! The windows are drawn with that device too, so nothing can be shown any more, and eframe
//! cannot take another one. The program therefore notes what is open, starts itself again,
//! and ends. The new one waits for the library until this one has given it back.

use crate::args::{self, Args};
use crate::session::Session;
use crate::tasks::lock;
use eframe::egui::{self, ViewportId};
use eframe::egui_wgpu::RenderState;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use viewer_render::wgpu::Device;

/// More restarts than this within [`WITHIN`] are no help.
const MOST: usize = 2;
const WITHIN: u64 = 5 * 60;
/// How often the device is asked while nothing else would notice.
const EVERY: Duration = Duration::from_secs(2);

/// For the new program: the times of all restarts, in seconds since 1970.
pub const FLAG: &str = "--restarted";

pub struct Restart {
    library: PathBuf,
    /// When this program was started for this reason.
    times: Vec<u64>,
    flow: bool,
    device: OnceLock<Device>,
    lost: Arc<AtomicBool>,
    /// What was open a moment ago, for a loss in the middle of a frame.
    latest: Mutex<Session>,
}

impl Restart {
    pub fn new(args: &Args, library: PathBuf) -> Self {
        Self {
            library,
            times: args.restarted.clone(),
            flow: args.flow.is_some(),
            device: OnceLock::new(),
            lost: Arc::default(),
            latest: Mutex::default(),
        }
    }

    /// Notices a loss from now on, also while nothing is drawn.
    pub fn watch(&self, state: &RenderState, ctx: &egui::Context) -> std::io::Result<()> {
        let device = state.device.clone();
        let _ = self.device.set(device.clone());
        let (lost, wake) = (Arc::clone(&self.lost), ctx.clone());
        state.device.set_device_lost_callback(move |reason, _| {
            eprintln!("graphics: the device was lost ({reason:?})");
            lost.store(true, Ordering::Release);
            wake.request_repaint_of(ViewportId::ROOT);
        });
        let (lost, wake) = (Arc::downgrade(&self.lost), ctx.clone());
        let watch = std::thread::Builder::new().name("graphics-watch".into());
        watch.spawn(move || {
            while let Some(lost) = lost.upgrade() {
                if viewer_render::is_lost(&device) {
                    lost.store(true, Ordering::Release);
                    wake.request_repaint_of(ViewportId::ROOT);
                    return;
                }
                drop(lost);
                std::thread::sleep(EVERY);
            }
        })?;
        Ok(())
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    /// Asks the device itself. For a panic, which wgpu may raise before it tells anybody.
    pub fn ask(&self) -> bool {
        self.is_lost() || self.device.get().is_some_and(viewer_render::is_lost)
    }

    pub fn note(&self, session: Session) {
        *lock(&self.latest) = session;
    }

    /// Starts the program again with what was noted last. This one has to end afterwards, with
    /// the exit code given back. The library should be closed already, as `--flow` waits for
    /// the new program here.
    pub fn start(&self) -> Result<u8, String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        let Some(times) = next(&self.times, now) else {
            return Err(
                "The graphics device stopped working several times in a few minutes. \
                 Nothing in the library was lost. An update of the graphics driver may help."
                    .into(),
            );
        };
        if let Err(e) = lock(&self.latest).save(&self.library) {
            // Then the new one shows the study list.
            eprintln!("graphics: what was open could not be noted: {}", e.kind());
        }
        let failed = |e: std::io::Error| {
            format!("The graphics device stopped working. Please start the program again. ({e})")
        };
        let program = std::env::current_exe().map_err(failed)?;
        let args = arguments(std::env::args_os().skip(1), &times);
        let mut child = std::process::Command::new(program)
            .args(args)
            .spawn()
            .map_err(failed)?;
        if !self.flow {
            return Ok(0);
        }
        // Whoever started the flow waits for this program only.
        let status = child.wait().map_err(failed)?;
        let code = status.code().and_then(|c| u8::try_from(c).ok());
        Ok(code.unwrap_or(1))
    }
}

/// The times to hand over, or None when it has been tried often enough.
fn next(times: &[u64], now: u64) -> Option<Vec<u64>> {
    let recent = times.iter().copied();
    let mut recent: Vec<u64> = recent.filter(|t| now.saturating_sub(*t) < WITHIN).collect();
    if recent.len() >= MOST {
        return None;
    }
    recent.push(now);
    Some(recent)
}

/// As before, but nothing is imported or opened a second time.
fn arguments(old: impl Iterator<Item = OsString>, times: &[u64]) -> Vec<OsString> {
    let mut new = Vec::new();
    let mut old = old;
    while let Some(arg) = old.next() {
        if arg == "--" {
            break;
        }
        if !args::is_option(&arg) {
            continue;
        }
        let value = args::WITH_VALUE.iter().any(|a| arg == **a);
        let value = value.then(|| old.next()).flatten();
        if arg != "--import" && arg != FLAG {
            new.push(arg);
            new.extend(value);
        }
    }
    let times: Vec<String> = times.iter().map(u64::to_string).collect();
    new.extend([FLAG.into(), times.join(",").into()]);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_restarts_in_five_minutes() {
        assert_eq!(next(&[], 1000), Some(vec![1000]));
        assert_eq!(next(&[1000], 1010), Some(vec![1000, 1010]));
        assert_eq!(next(&[1000, 1010], 1299), None);
        assert_eq!(next(&[1000, 1010], 1300), Some(vec![1010, 1300]));
        // The clock was set back.
        assert_eq!(next(&[1000, 1010], 5), None);
    }

    #[test]
    fn arguments_without_the_import() {
        let old =
            "a.dcm --library l --import a --software --restarted 1 --import b c --flow f d -- -e";
        let new = arguments(old.split(' ').map(OsString::from), &[1, 2]);
        let line: Vec<_> = new.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            line.join(" "),
            "--library l --software --flow f --restarted 1,2"
        );
        assert_eq!(
            crate::args::parse(new.into_iter()).unwrap().restarted,
            [1, 2]
        );
    }
}
