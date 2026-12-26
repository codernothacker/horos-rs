use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// A study with three slices and a report.
fn with_study(side: &Side) -> StudyId {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = write_study(dir.path(), 1, 3);
    paths.push(write(dir.path(), "sr", &report(1, 2, 1), EXPLICIT));
    side.import(&paths)
}

fn large_study(side: &Side, n: u32) -> StudyId {
    let dir = tempfile::tempdir().unwrap();
    side.import(&write_study(dir.path(), 1, n))
}

#[test]
fn a_study_is_sent_with_its_reports() {
    let (side, sink) = (Side::new(), Sink::new());
    let study = with_study(&side);
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    let done = side.finished(job);
    assert!(done.counts.is_complete());
    assert_eq!((done.counts.sent, done.problem), (4, None));
    assert_eq!(sink.distinct(), 4);
    let files = side.service.send_job_files(job).unwrap();
    assert!(files.iter().all(|f| f.state == FileState::Sent));
    let log = side.activity(ActivityKind::Send);
    assert_eq!((log.len(), log[0].counts.ok), (1, 4));
    assert_eq!(log[0].node.as_deref(), Some("sink"));

    side.service.clear_finished_send_jobs().unwrap();
    assert_eq!(side.service.send_jobs().unwrap(), []);
}

#[test]
fn connection_failures_are_retried_until_the_node_is_back() {
    let side = Side::new();
    side.quick_retries(1000);
    let study = with_study(&side);
    let port = free_port();
    let node = side.node("sink", port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    wait_for("some attempts", || {
        side.service.send_job_files(job).unwrap()[0].attempts >= 3
    });
    let waiting = side.job(job);
    assert_eq!(waiting.counts.waiting, 4);
    assert_eq!(waiting.problem, Some(Reason::CannotConnect));
    let sink = Sink::with(port, Duration::ZERO, None, |_| Status::SUCCESS);
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.count(), 4);
}

#[test]
fn attempts_are_limited_and_can_be_started_again() {
    let side = Side::new();
    side.quick_retries(3);
    let study = with_study(&side);
    let port = free_port();
    let node = side.node("sink", port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    assert_eq!(side.finished(job).counts.failed, 4);
    let files = side.service.send_job_files(job).unwrap();
    assert!(files.iter().all(|f| f.attempts == 3));

    let sink = Sink::with(port, Duration::ZERO, None, |_| Status::SUCCESS);
    side.service.retry_send_job(job).unwrap();
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.count(), 4);
}

#[test]
fn busy_nodes_are_tried_again_but_refusals_are_not() {
    let side = Side::new();
    side.quick_retries(1000);
    let study = with_study(&side);
    // Out of resources twice, then one refusal, then all is well.
    let sink = Sink::with(free_port(), Duration::ZERO, None, |n| match n {
        0 | 1 => Status::OUT_OF_RESOURCES,
        2 => Status::DATASET_MISMATCH,
        _ => Status::SUCCESS,
    });
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    let done = side.finished(job);
    assert_eq!((done.counts.sent, done.counts.failed), (3, 1));
    let files = side.service.send_job_files(job).unwrap();
    let failed = files.iter().find(|f| f.state == FileState::Failed);
    let failed = failed.unwrap();
    assert_eq!(failed.problem, Some(Reason::Answer(0xA900)));
    assert_eq!(failed.attempts, 1);
    assert_eq!(files.iter().filter(|f| f.attempts == 2).count(), 2);
}

#[test]
fn a_node_that_does_not_know_us_is_not_asked_again() {
    let side = Side::new();
    side.quick_retries(1000);
    let study = with_study(&side);
    let sink = Sink::with(free_port(), Duration::ZERO, Some(vec!["X".into()]), |_| {
        Status::SUCCESS
    });
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    let done = side.finished(job);
    assert_eq!(done.counts.failed, 4);
    assert_eq!(done.problem, Some(Reason::CallingAeRefused));
    let files = side.service.send_job_files(job).unwrap();
    assert!(files.iter().all(|f| f.attempts == 1));
}

/// Passes bytes on, and cuts each of the first connections after a while.
fn cutting_relay(to: u16, cuts: usize, after: usize) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else { return };
            let Ok(mut server) = TcpStream::connect(("127.0.0.1", to)) else {
                return;
            };
            let limit = if count.fetch_add(1, Ordering::SeqCst) < cuts {
                after
            } else {
                usize::MAX
            };
            let (mut back_from, mut back_to) =
                (server.try_clone().unwrap(), client.try_clone().unwrap());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut back_from, &mut back_to);
                let _ = back_to.shutdown(std::net::Shutdown::Both);
            });
            std::thread::spawn(move || {
                let (mut passed, mut buffer) = (0, [0; 512]);
                while let Ok(n @ 1..) = client.read(&mut buffer) {
                    passed += n;
                    if passed > limit || server.write_all(&buffer[..n]).is_err() {
                        break;
                    }
                }
                let _ = client.shutdown(std::net::Shutdown::Both);
                let _ = server.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    port
}

#[test]
fn a_lost_connection_goes_on_with_the_rest() {
    let (side, sink) = (Side::new(), Sink::new());
    side.quick_retries(1000);
    let study = large_study(&side, 30);
    let port = cutting_relay(sink.port, 3, 8000);
    let node = side.node("sink", port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.distinct(), 30);
    // At most the file whose answer was lost goes twice.
    assert!(sink.count() <= 33, "{}", sink.count());
}

#[test]
fn cancel_in_the_middle() {
    let side = Side::new();
    let study = large_study(&side, 60);
    let slow = Duration::from_millis(30);
    let sink = Sink::with(free_port(), slow, None, |_| Status::SUCCESS);
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    wait_for("a few files", || sink.count() >= 5);
    side.service.cancel_send_job(job).unwrap();
    let counts = side.job(job).counts;
    assert_eq!(counts.waiting, 0);
    std::thread::sleep(Duration::from_millis(500));
    let counts = side.job(job).counts;
    assert!(counts.sent >= 4 && counts.sent < 50, "{counts:?}");
    assert_eq!(counts.sent + counts.cancelled, 60);
    assert!(sink.count() as u32 <= counts.sent + 1);

    // Another job for this node is not held up, and this one can go on.
    side.service.retry_send_job(job).unwrap();
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.distinct(), 60);
}

#[test]
fn deleted_files_are_reported() {
    let (side, sink) = (Side::new(), Sink::new());
    let study = with_study(&side);
    let node = side.node("sink", sink.port, "SINK");
    // Not before the files are gone, however slow the computer is.
    let later = Schedule::After(Duration::from_secs(3600));
    let job = side.service.send_study(study, node, later).unwrap();
    let series = side.library.series(study).unwrap();
    let reports = series.iter().find(|s| s.modality == "SR").unwrap();
    side.library.delete_series(&[reports.id]).unwrap();
    assert_eq!(sink.count(), 0);
    side.service.retry_send_job(job).unwrap();
    let done = side.finished(job);
    assert_eq!((done.counts.sent, done.counts.missing), (3, 1));
    assert_eq!(done.problem, Some(Reason::Missing));
}

/// Writes the same file once more, as an encoder would that saves nothing.
struct Again;

impl viewer_library::Recoder<()> for Again {
    fn space(&self, _: &Path) -> std::io::Result<Result<u64, ()>> {
        Ok(Ok(1 << 20))
    }

    fn write(&self, from: &Path, to: &mut std::fs::File) -> std::io::Result<Result<(), ()>> {
        to.write_all(&std::fs::read(from)?)?;
        Ok(Ok(()))
    }
}

#[test]
fn files_that_get_a_new_place_meanwhile_are_sent() {
    let side = Side::new();
    let study = large_study(&side, 20);
    let files = side.library.study_files(study).unwrap();
    let images: Vec<_> = files.iter().map(|f| f.image).collect();
    // The first answer comes when all other files have been replaced: the send has begun, and
    // knows the old places.
    let library = side.library.clone();
    let all = images.clone();
    let sink = Sink::with(free_port(), Duration::ZERO, None, move |n| {
        if n == 0 {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let done = library.recode(&all, 0, &Again, &cancel, &|_| {}).unwrap();
            assert_eq!(done.done, 20);
        }
        Status::SUCCESS
    });
    let node = side.node("sink", sink.port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    let done = side.finished(job);
    assert!(files.iter().all(|f| !f.path.exists()));
    assert_eq!((done.counts.sent, done.problem), (20, None));
    assert_eq!((sink.count(), sink.distinct()), (20, 20));
    // Nothing went wrong, so nothing is said.
    let log = side.activity(ActivityKind::Send);
    assert_eq!(log.iter().map(|a| a.counts.failed).sum::<u32>(), 0);
}

#[test]
fn a_silent_node_does_not_hold_up_another() {
    let (side, sink) = (Side::new(), Sink::new());
    let study = with_study(&side);
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let silent_node = side.node("silent", port, "SILENT");
    let node = side.node("sink", sink.port, "SINK");
    let send = |node| side.service.send_study(study, node, Schedule::Now).unwrap();
    let stuck = send(silent_node);
    let _held = silent.accept().unwrap();
    assert!(side.finished(send(node)).counts.is_complete());
    assert_eq!(side.job(stuck).counts.waiting, 4);
}

#[test]
fn schedules() {
    let (side, sink) = (Side::new(), Sink::new());
    let study = with_study(&side);
    let node = side.node("sink", sink.port, "SINK");
    let send = |when| side.service.send_study(study, node, when);
    let window = |from, to| Schedule::Daily(TimeWindow { from, to });
    for bad in [window(5, 5), window(1440, 3), window(0, 1441)] {
        assert!(matches!(send(bad), Err(Error::Invalid(_))));
    }
    // Local time from the same source as the queue.
    let minute = || -> u16 {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let sql = "SELECT strftime('%H', 'now', 'localtime') * 60
            + strftime('%M', 'now', 'localtime')";
        db.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    let now = minute();
    let closed = send(window((now + 600) % 1440, (now + 660) % 1440)).unwrap();
    let open = send(window((now + 1430) % 1440, (now + 60) % 1440)).unwrap();
    assert!(side.finished(open).counts.is_complete());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(side.job(closed).counts.waiting, 4);
    // By hand it goes at once.
    side.service.retry_send_job(closed).unwrap();
    assert!(side.finished(closed).counts.is_complete());
}

#[test]
fn the_queue_goes_on_after_a_restart() {
    let side = Side::new();
    let study = with_study(&side);
    let port = free_port();
    let node = side.node("sink", port, "SINK");
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    wait_for("the first attempt", || side.job(job).problem.is_some());
    let mut settings = side.service.settings();
    settings.retry.first_delay = Duration::from_millis(1);
    side.service.set_settings(&settings).unwrap();
    // The next attempt is in 30 seconds, but the user is not that patient.
    side.service.retry_send_job(job).unwrap();
    let sink = Sink::with(port, Duration::ZERO, None, |_| Status::SUCCESS);
    let side = side.restart();
    assert!(side.finished(job).counts.is_complete());
    assert_eq!(sink.distinct(), 4);
}

#[test]
fn nodes_can_be_off_limits_or_removed() {
    let side = Side::new();
    let study = with_study(&side);
    let mut config = NodeConfig::new("query only", "127.0.0.1", 1, "Q");
    config.for_send = false;
    let node = side.service.add_node(&config).unwrap();
    let refused = side.service.send_study(study, node, Schedule::Now);
    assert!(matches!(refused, Err(Error::Invalid(_))));
    config.for_send = true;
    side.service.update_node(node, &config).unwrap();
    side.service.send_study(study, node, Schedule::Now).unwrap();
    side.service.remove_node(node).unwrap();
    assert_eq!(side.service.send_jobs().unwrap(), []);
}
