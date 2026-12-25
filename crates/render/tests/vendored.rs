//! The changed copies of wgpu-hal and egui-wgpu: see vendor/README.md.

use parking_lot::Mutex;
use std::path::Path;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use viewer_render::wgpu::hal::patient;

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
    let mut found = lock.split("[[package]]\n");
    let mut found = found
        .by_ref()
        .filter(|p| p.starts_with("name = \"egui-wgpu\"\n"));
    let ours = found.next().unwrap();
    assert!(found.next().is_none(), "more than one egui-wgpu");
    assert!(
        !ours.contains("source ="),
        "egui-wgpu is not the copy in vendor/. What to do is in vendor/README.md"
    );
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
