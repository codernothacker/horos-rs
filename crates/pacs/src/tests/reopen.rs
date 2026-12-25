//! Closing the program and opening it again at once.

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// In a process of its own, as the other tests start processes too.
fn in_child(test: &str) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{}\n{text}\n{errors}", out.status);
    println!("{text}");
}

/// Ends the load also when a round fails.
struct Done<'a>(&'a AtomicBool);

impl Drop for Done<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Close with work under way and open again. Gives the number of times that
/// the library was still in use, and the longest time that it was.
fn rounds(starting_processes: bool) -> (u32, Duration) {
    const ROUNDS: u32 = 200;
    let source = tempfile::tempdir().unwrap();
    let sink = Sink::with(free_port(), Duration::from_millis(2), None, |_| {
        Status::SUCCESS
    });
    let mut side = Side::new();
    let study = side.import(&write_study(source.path(), 1, 20));
    let node = side.node("sink", sink.port, "SINK");
    side.listen("OURS");
    let (mut refused, mut longest) = (0, Duration::ZERO);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for n in 0..6 {
            let done = &done;
            scope.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    if starting_processes && n < 2 {
                        Command::new("/usr/bin/true").status().unwrap();
                    } else {
                        std::hint::black_box((0..10_000u64).sum::<u64>());
                    }
                }
            });
        }
        let _done = Done(&done);
        for round in 0..ROUNDS {
            side.service.send_study(study, node, Schedule::Now).unwrap();
            let config = NodeConfig::new("sink", "127.0.0.1", sink.port, "SINK");
            let _ = side.service.test_node(&config).unwrap();
            std::thread::sleep(Duration::from_millis(u64::from(round % 10) * 5));
            let dir = side.close();
            let start = Instant::now();
            let path = dir.path().join("library");
            let mut waited = false;
            while let Err(e) = Library::open(&path) {
                assert!(matches!(e, viewer_library::Error::InUse), "{e}");
                assert!(start.elapsed() < Duration::from_secs(10));
                waited = true;
            }
            if waited {
                refused += 1;
                longest = longest.max(start.elapsed());
            }
            side = Side::at(dir);
        }
    });
    println!("{refused} of {ROUNDS} times in use after closing, up to {longest:?}");
    (refused, longest)
}

#[test]
fn reopened_at_once() {
    in_child("tests::reopen::reopened_at_once_child");
}

#[test]
#[ignore = "started by reopened_at_once"]
fn reopened_at_once_child() {
    assert_eq!(rounds(false).0, 0);
}

/// A new process has all open files for a moment, with the lock on them.
#[cfg(unix)]
#[test]
fn reopened_while_processes_start() {
    in_child("tests::reopen::reopened_while_processes_start_child");
}

#[cfg(unix)]
#[test]
#[ignore = "started by reopened_while_processes_start"]
fn reopened_while_processes_start_child() {
    assert_eq!(rounds(true).0, 0);
}

/// Blocking work outlives the task that asked for it.
fn close_with_work(work: Duration) -> (bool, Duration, bool) {
    let side = Side::new();
    let shared = side.service.shared().clone();
    let (started, wait) = std::sync::mpsc::channel();
    shared.clone().spawn(async move {
        tokio::task::spawn_blocking(move || {
            started.send(()).unwrap();
            std::thread::sleep(work);
            drop(shared);
        });
    });
    wait.recv().unwrap();
    let Side {
        service,
        library,
        dir,
    } = side;
    drop(library);
    let start = Instant::now();
    let ended = service.shutdown();
    let time = start.elapsed();
    (
        ended,
        time,
        Library::open(dir.path().join("library")).is_ok(),
    )
}

#[test]
fn shutdown_waits_for_blocking_work() {
    let (ended, time, reopened) = close_with_work(Duration::from_secs(1));
    assert!(
        ended && reopened && time >= Duration::from_millis(900),
        "{time:?}"
    );
}

#[test]
fn shutdown_tells_when_work_goes_on() {
    let (ended, time, reopened) = close_with_work(Duration::from_secs(20));
    assert!(!ended && !reopened);
    assert!(
        time < PacsService::SHUTDOWN_LIMIT + Duration::from_secs(3),
        "{time:?}"
    );
}
