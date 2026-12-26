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
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use viewer_render::wgpu::Device;
use viewer_render::wgpu::hal::patient;

/// More restarts than this within [`WITHIN`] are no help.
const MOST: usize = 2;
const WITHIN: u64 = 5 * 60;
/// How often the device is asked while nothing else would notice.
const EVERY: Duration = Duration::from_secs(2);

/// For the new program: the times of all restarts, in seconds since 1970.
pub const FLAG: &str = "--restarted";

pub struct Restart {
    /// The one that is open.
    library: Mutex<PathBuf>,
    /// When this program was started for this reason.
    times: Vec<u64>,
    flow: bool,
    device: OnceLock<Device>,
    lost: Arc<AtomicBool>,
    /// The user closed the program.
    closing: AtomicBool,
    /// A frame was drawn since the watch looked last. Each frame asks the device itself.
    drawn: Arc<AtomicBool>,
    /// What was open a moment ago, for a loss in the middle of a frame.
    latest: Mutex<Session>,
}

impl Restart {
    pub fn new(args: &Args, library: PathBuf) -> Self {
        Self {
            library: Mutex::new(library),
            times: args.restarted.clone(),
            flow: args.flow.is_some(),
            device: OnceLock::new(),
            lost: Arc::default(),
            closing: AtomicBool::new(false),
            drawn: Arc::default(),
            latest: Mutex::default(),
        }
    }

    /// The user has opened another one.
    pub fn set_library(&self, library: PathBuf) {
        *lock(&self.library) = library;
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
        let drawn = Arc::clone(&self.drawn);
        let watch = std::thread::Builder::new().name("graphics-watch".into());
        watch.spawn(move || {
            while let Some(lost) = lost.upgrade() {
                // With OpenGL only one thread at a time can use the device.
                let drawn = drawn.swap(false, Ordering::Relaxed);
                if !drawn && viewer_render::is_lost(&device) {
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

    /// After each frame, and before the end.
    pub fn note(&self, session: Session) {
        self.drawn.store(true, Ordering::Relaxed);
        *lock(&self.latest) = session;
    }

    /// From now on it is not started again when the device does not answer.
    pub fn closing(&self) {
        self.closing.store(true, Ordering::Relaxed);
    }

    /// A call of the driver never returned, and every other thread waits for it: possibly the
    /// one of the windows too, so nothing can be closed in order. For OpenGL only, where one
    /// thread at a time uses the device.
    pub fn end_stuck(&self) -> ! {
        static FIRST: AtomicBool = AtomicBool::new(true);
        if !FIRST.swap(false, Ordering::Relaxed) {
            // Another thread does it.
            loop {
                std::thread::park();
            }
        }
        eprintln!("graphics: the device does not answer any more");
        // A flow has no use for it: whoever started that waits for this program, and the new one
        // would wait for the library of this one.
        if !self.flow
            && !self.closing.load(Ordering::Relaxed)
            && let Err(message) = self.launch()
        {
            crate::report_error(&message, false);
        }
        end_now()
    }

    /// Starts the program again with what was noted last. This one has to end afterwards, with
    /// the exit code given back. The library should be closed already, as `--flow` waits for
    /// the new program here.
    pub fn start(&self) -> Result<u8, String> {
        let mut child = self.launch()?;
        if !self.flow {
            return Ok(0);
        }
        // Whoever started the flow waits for this program only.
        let status = child.wait().map_err(failed)?;
        let code = status.code().and_then(|c| u8::try_from(c).ok());
        Ok(code.unwrap_or(1))
    }

    fn launch(&self) -> Result<Child, String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |d| d.as_secs());
        let Some(times) = next(&self.times, now) else {
            return Err(
                "The graphics device stopped working several times in a few minutes. \
                 Nothing in the library was lost. An update of the graphics driver may help."
                    .into(),
            );
        };
        let library = lock(&self.library).clone();
        if let Err(e) = lock(&self.latest).save(&library) {
            // Then the new one shows the study list.
            eprintln!("graphics: what was open could not be noted: {}", e.kind());
        }
        let program = std::env::current_exe().map_err(failed)?;
        let args = arguments(std::env::args_os().skip(1), &library, &times);
        Command::new(program).args(args).spawn().map_err(failed)
    }
}

fn failed(e: std::io::Error) -> String {
    format!("The graphics device stopped working. Please start the program again. ({e})")
}

/// Without the end of the libraries: that of the driver would wait for the same call.
fn end_now() -> ! {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // SAFETY: it is this process.
        unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    }
    std::process::abort()
}

/// `--gpu-stuck`: a call that never returns, soon after the start, and a short limit.
pub fn try_stuck(device: Device) {
    patient::set_limit(Duration::from_secs(3));
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        if viewer_render::occupy(&device, Duration::from_secs(3600)) {
            return;
        }
        // No OpenGL here. The rest can still be tried.
        let context = parking_lot::Mutex::new(());
        let _held = context.lock();
        std::thread::scope(|scope| {
            scope.spawn(|| drop(patient::lock(&context)));
        });
    });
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

/// As before, but nothing is imported or opened a second time, and with the library that was
/// open last.
fn arguments(old: impl Iterator<Item = OsString>, library: &Path, times: &[u64]) -> Vec<OsString> {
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
        if arg != "--import"
            && arg != "--library"
            && arg != "--address"
            && arg != "--gpu-stuck"
            && arg != FLAG
        {
            new.push(arg);
            new.extend(value);
        }
    }
    new.extend(["--library".into(), library.into()]);
    let times: Vec<String> = times.iter().map(u64::to_string).collect();
    new.extend([FLAG.into(), times.join(",").into()]);
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window gets another size while another thread gives work to the graphics card.
    #[test]
    fn a_busy_graphics_card_does_not_end_the_program() {
        use eframe::egui_wgpu::patient::until_idle;
        use viewer_render::wgpu::Error;
        let error = |text: &str| {
            Some(Error::Validation {
                source: "source".into(),
                description: text.to_owned(),
            })
        };
        // The words of wgpu 30.
        let busy = "In Surface::configure\n  Failed to wait for GPU to come idle before \
                    reconfiguring the Surface";
        let mut tries = 0;
        let last = until_idle(Duration::from_secs(60), || {
            tries += 1;
            error(busy).filter(|_| tries < 5)
        });
        assert!(last.is_none() && tries == 5);
        // Anything else is told at once, and nothing is waited for without an end.
        let mut tries = 0;
        let last = until_idle(Duration::from_secs(60), || {
            tries += 1;
            error("Surface width and height must be within the limits")
        });
        assert!(last.is_some() && tries == 1);
        assert!(until_idle(Duration::from_millis(20), || error(busy)).is_some());
    }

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
        let old = "a.dcm --library l --gpu-stuck --import a --software --restarted 1 --import b --flow f d -- -e";
        let new = arguments(
            old.split(' ').map(OsString::from),
            Path::new("now"),
            &[1, 2],
        );
        let line: Vec<_> = new.iter().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            line.join(" "),
            "--software --flow f --library now --restarted 1,2"
        );
        assert_eq!(
            crate::args::parse(new.into_iter()).unwrap().restarted,
            [1, 2]
        );
    }
}
