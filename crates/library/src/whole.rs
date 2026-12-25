//! Files that appear as a whole.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Another program finds either the old file or the whole new one, never a part. No other file
/// is touched: the new one is written beside it with a name that nothing has.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let (mut file, beside) = new_beside(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let written = written.and_then(|()| std::fs::rename(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

fn new_beside(path: &Path) -> io::Result<(File, PathBuf)> {
    let program = std::process::id();
    for n in 0..10_000 {
        let beside = path.with_file_name(format!(".viewer-{program}-{n}.part"));
        match File::create_new(&beside) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            made => return Ok((made?, beside)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn no_other_file_is_touched() {
        let dir = tempfile::tempdir().unwrap();
        let of = |name: &str| dir.path().join(name);
        let taken = format!(".viewer-{}-0.part", std::process::id());
        let others = [
            "table.new",
            "table.csv.new",
            "table.csv.part",
            "table",
            &taken,
        ];
        for name in others {
            fs::write(of(name), name).unwrap();
        }
        fs::write(of("table.csv"), "old").unwrap();
        write_whole(&of("table.csv"), b"new").unwrap();
        assert_eq!(fs::read(of("table.csv")).unwrap(), b"new");
        // In the place of a folder there can be no file.
        fs::create_dir(of("folder")).unwrap();
        fs::write(of("folder/a"), "a").unwrap();
        assert!(write_whole(&of("folder"), b"new").is_err());
        for name in others {
            assert_eq!(fs::read(of(name)).unwrap(), name.as_bytes());
        }
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), others.len() + 2);
    }
}
