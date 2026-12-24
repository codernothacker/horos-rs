use super::*;

fn rule(node: NodeId, trigger: Trigger) -> RuleConfig {
    RuleConfig {
        name: "rule".into(),
        enabled: true,
        node,
        filter: Default::default(),
        trigger,
        images_only: false,
        schedule: Schedule::Now,
    }
}

/// Long enough for the rules to have seen everything.
fn settle(side: &Side) {
    std::thread::sleep(Duration::from_millis(1200));
    wait_for("the queue", || {
        let jobs = side.service.send_jobs().unwrap();
        jobs.iter().all(|j| j.counts.is_finished())
    });
}

#[test]
fn received_objects_are_routed_once() {
    let (side, sink) = (Side::new(), Sink::new());
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let node = side.node("sink", sink.port, "SINK");
    // What was there before is left alone, as are imports.
    let old = write_study(dir.path(), 1, 2);
    side.import(&old);
    let id = side
        .service
        .add_rule(&rule(node, Trigger::Received))
        .unwrap();
    let new = write_study(dir.path(), 1, 5);
    store(port, "CT", &new[2..]);
    wait_for("routing", || sink.count() == 3);
    // Duplicates and a restart change nothing.
    store(port, "CT", &new[2..]);
    settle(&side);
    let side = side.restart();
    let port = side.wait_listening();
    store(port, "CT", &new[2..]);
    settle(&side);
    assert_eq!(sink.count(), 3);
    // A duplicate of an object that this rule has not seen is new to it.
    store(port, "CT", &new[..1]);
    wait_for("routing", || sink.count() == 4);
    settle(&side);
    assert_eq!((sink.count(), sink.distinct()), (4, 4));
    let log = side.activity(ActivityKind::Route);
    assert_eq!(log.iter().map(|a| a.counts.ok).sum::<u32>(), 4);

    // Another rule for the same node queues them again.
    let mut changed = rule(node, Trigger::Received);
    changed.enabled = false;
    side.service.update_rule(id, &changed).unwrap();
    side.service
        .add_rule(&rule(node, Trigger::Received))
        .unwrap();
    store(port, "CT", &new[..1]);
    wait_for("the second rule", || sink.count() == 5);
}

#[test]
fn filter_trigger_and_images_only() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let sinks = [Sink::new(), Sink::new(), Sink::new()];
    let nodes: Vec<_> = (0..3)
        .map(|n| side.node(&format!("sink {n}"), sinks[n].port, &format!("SINK{n}")))
        .collect();
    let mut by_name = rule(nodes[0], Trigger::Both);
    by_name.filter.patient_name = "patient2".into();
    let mut images = rule(nodes[1], Trigger::Imported);
    images.images_only = true;
    images.filter.modalities = vec!["SR".into()];
    let received = rule(nodes[2], Trigger::Received);
    for rule in [by_name, images, received] {
        side.service.add_rule(&rule).unwrap();
    }
    let one = write_study(dir.path(), 1, 2);
    let mut two = write_study(dir.path(), 2, 2);
    two.push(write(dir.path(), "sr", &report(2, 2, 1), EXPLICIT));
    side.import(&one);
    side.import(&two);
    settle(&side);
    let sent = |n: usize| {
        let mut uids = sinks[n].uids.lock().unwrap().clone();
        uids.sort();
        uids
    };
    let slices = [sop_uid(2, 1, 1), sop_uid(2, 1, 2)];
    assert_eq!(sent(0), [&slices[..], &[sop_uid(2, 2, 1)]].concat());
    assert_eq!(sent(1), slices);
    assert_eq!(sent(2), [] as [String; 0]);
}

#[test]
fn objects_do_not_go_back_and_loops_end() {
    let (a, b, dir) = (Side::new(), Side::new(), tempfile::tempdir().unwrap());
    let (port_a, port_b) = (a.listen("A"), b.listen("B"));
    // A does not know who B is when it calls, so only the rule ends the loop.
    let to_b = a.node("b", port_b, "B_IN");
    let to_a = b.node("a", port_a, "A_IN");
    a.service.add_rule(&rule(to_b, Trigger::Both)).unwrap();
    b.service.add_rule(&rule(to_a, Trigger::Both)).unwrap();
    a.import(&write_study(dir.path(), 1, 3));
    wait_for("both ways", || {
        let received = a.activity(ActivityKind::Receive);
        received.iter().map(|r| r.counts.ok).sum::<u32>() == 3
    });
    settle(&a);
    settle(&b);
    let ok = |side: &Side| {
        let received = side.activity(ActivityKind::Receive);
        received.iter().map(|r| r.counts.ok).sum::<u32>()
    };
    assert_eq!((ok(&a), ok(&b)), (3, 3));
    assert_eq!((a.image_count(), b.image_count()), (3, 3));

    // Known nodes do not even get it back once.
    let config = NodeConfig::new("a", "127.0.0.1", port_a, "A");
    b.service.update_node(to_a, &config).unwrap();
    a.import(&write_study(dir.path(), 2, 2));
    wait_for("the second study", || b.image_count() == 5);
    settle(&b);
    assert_eq!(ok(&a), 3);
}

/// The process ends between the receipt and the rules.
#[test]
fn pending_objects_are_routed_on_the_next_start() {
    let (side, sink) = (Side::new(), Sink::new());
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let node = side.node("sink", sink.port, "SINK");
    side.service
        .add_rule(&rule(node, Trigger::Received))
        .unwrap();
    store(port, "CT", &write_study(dir.path(), 1, 3));
    let side = side.restart();
    wait_for("routing", || sink.distinct() == 3);
    settle(&side);
    assert_eq!(sink.distinct(), 3);
    // On a busy computer the sending has begun before the restart. The one
    // that was under way may go twice then.
    assert!(sink.count() <= 4, "{}", sink.count());
}
