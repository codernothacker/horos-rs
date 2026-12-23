//! A disk that is really full, for the library as it is.
#![cfg(target_os = "macos")]

use std::process::Command;

use super::*;

/// A small disk image, detached at the end.
struct SmallDisk {
    mount: PathBuf,
    _dir: TempDir,
}

fn hdiutil(args: &[&str]) {
    let output = Command::new("/usr/bin/hdiutil").args(args).output();
    let output = output.unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
}

impl SmallDisk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (image, mount) = (dir.path().join("disk.dmg"), dir.path().join("disk"));
        std::fs::create_dir(&mount).unwrap();
        let (i, m) = (image.to_str().unwrap(), mount.to_str().unwrap());
        hdiutil(&[
            "create", "-size", "100m", "-fs", "HFS+", "-volname", "small", i,
        ]);
        hdiutil(&["attach", "-nobrowse", "-mountpoint", m, i]);
        Self { mount, _dir: dir }
    }
}

impl Drop for SmallDisk {
    fn drop(&mut self) {
        let mount = self.mount.to_str().unwrap();
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force", mount])
            .output();
    }
}

/// The library keeps 512 MiB free, which this disk never has.
#[test]
#[ignore = "mounts a disk image"]
fn a_small_disk_refuses_objects() {
    let disk = SmallDisk::new();
    let library = Library::open(disk.mount.join("library")).unwrap();
    let service = PacsService::open(library.clone()).unwrap();
    let mut settings = service.settings();
    settings.listener.enabled = true;
    settings.listener.port = free_port();
    service.set_settings(&settings).unwrap();
    wait_for("the listener", || {
        matches!(service.listener_state(), ListenerState::Running { .. })
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = write_study(dir.path(), 1, 3);
    let report = store(settings.listener.port, "SENDER", &paths);
    assert_eq!(statuses(&report), [0xA700; 3]);
    assert_eq!(files(&library.incoming_dir()).len(), 0);
    assert_eq!(library.studies(&StudyQuery::default()).unwrap().total, 0);
    assert!(service.shutdown());
}
