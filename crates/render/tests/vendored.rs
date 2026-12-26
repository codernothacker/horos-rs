//! The changed copies of wgpu-hal, egui-wgpu and eframe: see vendor/README.md.

use parking_lot::Mutex;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use viewer_render::wgpu::hal::{pace::Pace, patient};

/// With a new wgpu, cargo takes the original again and only prints a warning.
#[test]
fn every_program_has_the_changed_copy() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for file in ["Cargo.lock", "fuzz/Cargo.lock"] {
        let lock = std::fs::read_to_string(root.join(file)).unwrap();
        let lock = lock.replace("\r\n", "\n");
        let packages = |name: &str| {
            let name = format!("name = \"{name}\"\n");
            let found = lock.split("[[package]]\n").filter(|p| p.starts_with(&name));
            found.map(str::to_owned).collect::<Vec<_>>()
        };
        let version = |p: &str| p.lines().nth(1).unwrap().to_owned();
        let (hal, core) = (packages("wgpu-hal"), packages("wgpu-core"));
        assert_eq!(
            (hal.len(), core.len()),
            (1, 1),
            "{file}: more than one wgpu"
        );
        assert!(
            !hal[0].contains("source =") && version(&hal[0]) == version(&core[0]),
            "{file}: wgpu-hal is not the copy in vendor/. What to do is in vendor/README.md"
        );
    }
}

/// Only the viewer itself has windows.
#[test]
fn the_viewer_has_the_changed_copy_for_windows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lock = std::fs::read_to_string(root.join("Cargo.lock")).unwrap();
    let lock = lock.replace("\r\n", "\n");
    for name in ["egui-wgpu", "eframe"] {
        let begin = format!("name = \"{name}\"\n");
        let mut found = lock
            .split("[[package]]\n")
            .filter(|p| p.starts_with(&begin));
        let ours = found.next().unwrap();
        assert!(found.next().is_none(), "more than one {name}");
        assert!(
            !ours.contains("source ="),
            "{name} is not the copy in vendor/. What to do is in vendor/README.md"
        );
    }
}

/// The original gave up after one second, and with that the program.
#[test]
fn a_long_call_of_the_driver_is_waited_for() {
    let context = Mutex::new(0);
    let (held, is_held) = channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut used = context.lock();
            held.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(3000));
            *used += 1;
        });
        is_held.recv().unwrap();
        let drawing: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let started = Instant::now();
                    *patient::lock(&context) += 1;
                    started.elapsed()
                })
            })
            .collect();
        for thread in drawing {
            assert!(thread.join().unwrap() > Duration::from_millis(2500));
        }
    });
    assert_eq!(*context.lock(), 3);
}

/// Something is wrong when nobody lets go. Then it is better to end than to stand still. In a
/// program of its own, as the limit holds for all.
#[test]
fn it_does_not_wait_for_ever() {
    const CHILD: &str = "VIEWER_TEST_STUCK";
    if std::env::var_os(CHILD).is_some() {
        patient::set_limit(Duration::from_millis(50));
        patient::on_stuck(|| std::process::exit(7));
        let context = Mutex::new(());
        let _held = context.lock();
        std::thread::scope(|scope| {
            scope.spawn(|| drop(patient::lock(&context)));
        });
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "it_does_not_wait_for_ever", "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("waiting for the OpenGL context"), "{said}");
}

/// Frames that end after `length`, and a sign for each of them, as DXGI has it.
struct Frames {
    now: u32,
    length: u32,
    signs: u32,
    /// When each one ends. They are drawn one after the other.
    under_way: Vec<u32>,
}

impl Frames {
    const LIMIT: u32 = 1000;

    fn new(length: u32) -> Self {
        Self {
            now: 0,
            length,
            signs: 1,
            under_way: Vec::new(),
        }
    }

    fn wait(&mut self) -> Result<bool, ()> {
        let until = self.now + Self::LIMIT;
        while self.signs == 0 {
            match self.under_way.first() {
                Some(end) if *end <= until => self.end_one(),
                _ => {
                    self.now = until;
                    return Ok(false);
                }
            }
        }
        self.signs -= 1;
        Ok(true)
    }

    fn end_one(&mut self) {
        self.now = self.now.max(self.under_way.remove(0));
        self.signs += 1;
    }

    /// Begins a frame, and says how many are under way then and how long that took.
    fn draw(&mut self, pace: &mut Pace) -> (usize, u32) {
        let before = self.now;
        pace.wait(|| self.wait()).unwrap();
        let now = self.now;
        let free = self.under_way.last().copied().unwrap_or(0).max(now);
        self.under_way.push(free + self.length);
        let under_way = self.under_way.iter().filter(|end| **end > now).count();
        (under_way, now - before)
    }
}

/// The original had one frame more under way for ever after a slow one.
#[test]
fn after_a_slow_frame_the_next_ones_are_waited_for_again() {
    let (mut frames, mut pace) = (Frames::new(100), Pace::default());
    let draw = |frames: &mut Frames, pace: &mut Pace, count| {
        let drawn: Vec<_> = (0..count).map(|_| frames.draw(pace)).collect();
        drawn
    };
    assert!(draw(&mut frames, &mut pace, 5).iter().all(|d| d.0 == 1));
    // One slow frame, some, and as many as on a slow computer while a window changes its size.
    let slow = [
        (2, 1100, 1),
        (4, 1700, 1),
        (30, 1300, 1),
        (2, 3200, 2),
        (12, 4300, 2),
    ];
    for (slow, length, most) in slow {
        frames.length = length;
        let drawn = draw(&mut frames, &mut pace, slow);
        assert_eq!(drawn.iter().map(|d| d.0).max(), Some(most), "{drawn:?}");
        frames.length = 100;
        draw(&mut frames, &mut pace, 40);
        let after = draw(&mut frames, &mut pace, 10);
        assert!(after.iter().all(|d| *d == (1, 100)), "{after:?}");
    }
}

/// A sign can be lost for good. That must not make every frame wait until the time limit.
#[test]
fn a_lost_sign_is_not_waited_for_for_ever() {
    let (mut frames, mut pace) = (Frames::new(100), Pace::default());
    frames.signs = 0;
    let waited: Vec<_> = (0..100).map(|_| frames.draw(&mut pace).1).collect();
    let long: Vec<_> = (0..100).filter(|n| waited[*n] >= Frames::LIMIT).collect();
    // The first one, as with the original, and six times further and further apart.
    assert_eq!(long, [0, 1, 3, 6, 11, 20, 37], "{waited:?}");
}
