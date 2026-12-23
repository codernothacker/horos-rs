use super::*;

/// 2,000 objects over four associations, a tenth of them twice.
#[test]
fn many_objects_over_four_associations() {
    const EACH: u32 = 500;
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS");
    let path = |i: u32| dir.path().join(i.to_string());
    for i in 1..=4 * EACH {
        // Five studies, spread over all associations.
        write(
            dir.path(),
            &i.to_string(),
            &slice(i % 5 + 1, 1, i),
            EXPLICIT,
        );
    }
    let threads: Vec<_> = (0..4u32)
        .map(|n| {
            // The first 50 of another association, at the same time.
            let twin = n ^ 1;
            let mut paths = Vec::new();
            for i in 1..=EACH {
                paths.push(path(n * EACH + i));
                if i <= 50 {
                    paths.push(path(twin * EACH + i));
                }
            }
            std::thread::spawn(move || store(port, "SENDER", &paths))
        })
        .collect();
    for thread in threads {
        let report = thread.join().unwrap();
        assert!(statuses(&report).iter().all(|s| *s == 0));
    }
    assert_eq!(side.image_count(), 2000);
    assert_eq!(side.studies().len(), 5);
    let mut uids: Vec<_> = side
        .studies()
        .iter()
        .flat_map(|s| side.library.study_files(s.id).unwrap())
        .map(|f| {
            assert!(f.path.is_file());
            f.sop_instance_uid.unwrap()
        })
        .collect();
    uids.sort();
    uids.dedup();
    assert_eq!(uids.len(), 2000);
    assert_eq!(files(&side.library.root().join("files")).len(), 2000);
    assert_eq!(files(&side.library.incoming_dir()).len(), 0);
    let log = side.activity(ActivityKind::Receive);
    assert_eq!(log.iter().map(|a| a.counts.ok).sum::<u32>(), 2200);
    assert_eq!(log.iter().map(|a| a.counts.duplicates).sum::<u32>(), 200);
    assert_eq!(side.activity(ActivityKind::KeptFirstDuplicate), []);
}
