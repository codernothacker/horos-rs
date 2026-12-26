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
        earlier: None,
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

/// A study of patient 1 on another day.
fn dated(dir: &Path, study: u32, day: &str, modality: &str, name: &str) -> PathBuf {
    let mut o = slice(study, 1, 1);
    set(&mut o, tags::PATIENT_NAME, VR::PN, name);
    set(&mut o, tags::PATIENT_ID, VR::LO, "ID1");
    set(&mut o, tags::PATIENT_BIRTH_DATE, VR::DA, "19600101");
    set(&mut o, tags::STUDY_DATE, VR::DA, day);
    set(&mut o, tags::MODALITY, VR::CS, modality);
    write(dir, &format!("dated-{study}"), &o, EXPLICIT)
}

#[test]
fn earlier_studies_go_along_once() {
    let (side, sink) = (Side::new(), Sink::new());
    let dir = tempfile::tempdir().unwrap();
    let node = side.node("sink", sink.port, "SINK");
    let mine = "Test^Patient1";
    for (study, day, modality, name) in [
        (2, "20200101", "CT", mine),
        (3, "20210101", "CT", mine),
        (4, "20220101", "MR", mine),
        // The same number, and somebody else.
        (5, "20230101", "CT", "Other^Name"),
        // Later than the one that arrives.
        (6, "20250101", "CT", mine),
    ] {
        side.import(&[dated(dir.path(), study, day, modality, name)]);
    }
    let mut config = rule(node, Trigger::Both);
    config.earlier = Some(Earlier {
        count: 1,
        same_modality: true,
        same_description: false,
    });
    // It is not asked of the earlier ones.
    config.filter.study_date = Some(viewer_library::DateRange::Between {
        from: Some("20240101".into()),
        to: None,
    });
    let id = side.service.add_rule(&config).unwrap();
    let side = side.restart();
    assert_eq!(side.service.rules().unwrap()[0].config, config);
    let new = side.import(&[dated(dir.path(), 7, "20240601", "CT", mine)]);
    wait_for("both", || sink.count() == 2);
    side.service.note_imported(&[new]).unwrap();
    settle(&side);
    let sent = || {
        let mut uids = sink.uids.lock().unwrap().clone();
        uids.sort();
        uids
    };
    assert_eq!(sent(), [sop_uid(3, 1, 1), sop_uid(7, 1, 1)]);

    // Two of any kind: the one that has gone already is not sent again.
    config.earlier = Some(Earlier {
        count: 2,
        same_modality: false,
        same_description: false,
    });
    side.service.update_rule(id, &config).unwrap();
    side.import(&[dated(dir.path(), 8, "20240701", "CT", mine)]);
    wait_for("the others", || sink.count() == 4);
    settle(&side);
    let expected = [3, 4, 7, 8].map(|n| sop_uid(n, 1, 1));
    // Of the two before that day one is number 7, which was sent when it came.
    assert_eq!(sent(), expected);

    // Nothing is left of a rule, or of the rules of a node.
    side.service.remove_rule(id).unwrap();
    assert_eq!(side.service.rules().unwrap(), []);
    side.service.add_rule(&config).unwrap();
    side.service.remove_node(node).unwrap();
    let left: std::collections::BTreeMap<i64, Earlier> =
        side.service.shared().db.stored("rule-earlier").unwrap();
    assert!(left.is_empty());
}

#[test]
fn a_rule_is_applied_by_hand() {
    let (side, sink) = (Side::new(), Sink::new());
    let dir = tempfile::tempdir().unwrap();
    let port = side.listen("OURS");
    let node = side.node("sink", sink.port, "SINK");
    let mut one = write_study(dir.path(), 1, 2);
    one.push(write(dir.path(), "sr", &report(1, 2, 1), EXPLICIT));
    let one = side.import(&one);
    let mr = side.import(&[dated(dir.path(), 2, "20200101", "MR", "Test^Patient1")]);
    let mut config = rule(node, Trigger::Received);
    config.enabled = false;
    config.images_only = true;
    config.filter.modalities = vec!["CT".into()];
    let id = side.service.add_rule(&config).unwrap();
    let apply = |studies: &[StudyId]| side.service.apply_rule(id, studies).unwrap();

    let applied = apply(&[one, mr, one, StudyId(9999)]);
    assert_eq!(
        (applied.jobs.len(), applied.files, applied.others),
        (1, 2, 1)
    );
    assert!(side.finished(applied.jobs[0]).counts.is_complete());
    assert_eq!(side.job(applied.jobs[0]).rule, Some(id));
    assert_eq!(sink.count(), 2);
    // Again, as somebody asks for it.
    let applied = apply(&[one]);
    side.finished(applied.jobs[0]);
    assert_eq!((sink.count(), sink.distinct()), (4, 2));

    // When it is switched on, it does not send them once more by itself.
    config.enabled = true;
    side.service.update_rule(id, &config).unwrap();
    side.service.note_imported(&[one]).unwrap();
    settle(&side);
    assert_eq!(sink.count(), 4);

    // What came from that node does not go back.
    store(port, "SINK", &write_study(dir.path(), 3, 2));
    wait_for("the study", || side.image_count() == 6);
    settle(&side);
    let here = |s: &StudyRow| s.study_instance_uid == Some(study_uid(3));
    let theirs = side.studies().into_iter().find(here).unwrap().id;
    let applied = apply(&[theirs]);
    assert_eq!((applied.jobs.len(), applied.from_there), (0, 2));

    // With earlier studies, each once although one of them is chosen too.
    config.images_only = false;
    config.filter = Default::default();
    config.earlier = Some(Earlier {
        count: 5,
        same_modality: false,
        same_description: false,
    });
    side.service.update_rule(id, &config).unwrap();
    let new = side.import(&[dated(dir.path(), 4, "20240601", "MR", "Test^Patient1")]);
    settle(&side);
    let applied = apply(&[new, mr]);
    assert_eq!((applied.files, applied.earlier), (2, 0));
    let applied = apply(&[new]);
    assert_eq!((applied.files, applied.earlier), (2, 1));

    let missing = side.service.apply_rule(RuleId(99), &[one]);
    assert!(matches!(missing, Err(Error::NotFound(_))));
    let mut config = side.service.nodes().unwrap()[0].config.clone();
    config.for_send = false;
    side.service.update_node(node, &config).unwrap();
    assert!(side.service.apply_rule(id, &[one]).is_err());
}
