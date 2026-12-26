//! The process is killed while it receives, and while it sends.

use std::process::{Child, Command, Stdio};

use viewer_library::WatchOptions;

use super::*;

/// The service in a process of its own, until it is killed.
#[test]
#[ignore = "started by the other tests of this module"]
fn child() {
    let Ok(root) = std::env::var("VIEWER_PACS_CHILD") else {
        return;
    };
    let library = Library::open(root).unwrap();
    let _service = PacsService::open(library).unwrap();
    std::thread::sleep(Duration::from_secs(120));
}

struct Killed(Child, std::path::PathBuf);

impl Killed {
    fn start(dir: &TempDir, crash_at: &str) -> Self {
        let log = dir.path().join("child.log");
        let errors = std::fs::File::create(&log).unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::crash::child", "--ignored", "--nocapture"])
            .env("VIEWER_PACS_CHILD", dir.path().join("library"))
            .env("VIEWER_PACS_CRASH", crash_at)
            .stdout(Stdio::null())
            .stderr(errors)
            .spawn();
        Self(child.unwrap(), log)
    }

    /// Wait until it listens. When it ended instead, say why.
    #[track_caller]
    fn wait_listening(&mut self, port: u16) {
        let start = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            let log = || std::fs::read_to_string(&self.1).unwrap_or_default();
            if let Some(status) = self.0.try_wait().unwrap() {
                panic!("the child ended with {status}: {}", log());
            }
            let waited = start.elapsed();
            assert!(waited < Duration::from_secs(30), "no listener: {}", log());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn receive_and_crash(at: &str) {
    let (side, sink) = (Side::new(), Sink::new());
    let source = tempfile::tempdir().unwrap();
    let paths = write_study(source.path(), 1, 3);
    // Settings for the child.
    let port = side.listen("OURS");
    let node = side.node("sink", sink.port, "SINK");
    let rule = RuleConfig {
        name: String::new(),
        enabled: true,
        node,
        filter: Default::default(),
        trigger: Trigger::Received,
        images_only: false,
        schedule: Schedule::Now,
        earlier: None,
    };
    side.service.add_rule(&rule).unwrap();
    let dir = side.close();

    let mut child = Killed::start(&dir, at);
    child.wait_listening(port);
    let report = store(port, "SENDER", &paths);
    // Not one success was promised.
    assert!(report.interrupted.is_some());
    assert_eq!(report.accepted(), 0);
    assert!(!child.0.wait().unwrap().success());
    drop(child);

    let side = Side::at(dir);
    let waiting = files(&side.library.incoming_dir());
    assert_eq!(waiting.len() as u32 + side.image_count(), 1, "{at}");
    let watch = side.library.watch_incoming(WatchOptions {
        interval: Duration::from_millis(50),
        settle: Duration::from_millis(100),
        ..Default::default()
    });
    let watch = watch.unwrap();
    wait_for("the watch", || side.image_count() == 1);
    wait_for("the watch", || {
        files(&side.library.incoming_dir()).is_empty()
    });
    let studies: Vec<_> = side.studies().iter().map(|s| s.id).collect();
    // As the application does. It counts as received, not as imported.
    side.service.note_imported(&studies).unwrap();
    wait_for("the rule", || sink.count() == 1);

    // The sender tries all of them again.
    let port = side.wait_listening();
    assert_eq!(statuses(&store(port, "SENDER", &paths)), [0; 3]);
    assert_eq!(side.image_count(), 3);
    assert_eq!(files(&side.library.root().join("files")).len(), 3);
    wait_for("the rule", || sink.count() == 3);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!((sink.count(), sink.distinct()), (3, 3));
    watch.cancel();
}

/// The file has its final name and is not in the database.
#[test]
fn killed_before_the_import() {
    receive_and_crash("before import");
}

/// It is in the database, and the sender has no answer.
#[test]
fn killed_after_the_import() {
    receive_and_crash("after import");
}

#[test]
fn killed_while_sending() {
    let side = Side::new();
    let source = tempfile::tempdir().unwrap();
    let study = side.import(&write_study(source.path(), 1, 40));
    let slow = Duration::from_millis(30);
    let port = free_port();
    let node = side.node("sink", port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    // Nobody listens yet, so nothing was sent when this service ends.
    wait_for("an attempt", || side.job(job).problem.is_some());
    side.service.retry_send_job(job).unwrap();
    let dir = side.close();

    let sink = Sink::with(port, slow, None, |_| Status::SUCCESS);
    let child = Killed::start(&dir, "");
    wait_for("a few objects", || sink.count() >= 10);
    drop(child);
    let before = sink.count();
    assert!(before < 40);

    let side = Side::at(dir);
    let recorded = side.job(job).counts.sent as usize;
    assert!(recorded + 1 >= before, "{recorded} of {before}");
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.distinct(), 40);
    // Only the one that was under way may have gone twice.
    assert!(sink.count() <= 41, "{}", sink.count());
}
