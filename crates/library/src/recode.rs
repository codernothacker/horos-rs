//! Files of the library with their pixels in another encoding, as after compressing them
//! without loss.
//!
//! Somebody else writes the new file. This module puts it in the place of the old one, and
//! only after it has read it back from the disk and found the same pixels and the same other
//! elements in it (see `compare.rs`).
//!
//! # When the program is killed
//! The new file gets an id of its own, which is in the journal, and is complete and flushed in
//! its folder before one transaction gives the image the new id and puts the old one into the
//! journal. So the row always points to a whole file. What the journal has left is removed with
//! the next sweep.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rusqlite::{OptionalExtension, params};

use crate::error::{Error, Result, is_disk_full};
use crate::inner::{Inner, lock};
use crate::model::*;
use crate::store::Existing;
use crate::{compare, content, parse};

/// Compressing keeps a processor busy, and the program goes on meanwhile.
const MOST_WORKERS: usize = 4;
/// After so many files the old ones are removed.
const SWEEP: usize = 32;

/// Writes the new file. `W` says why it does not, for a file that has to stay as it is.
pub trait Recoder<W>: Sync {
    /// The most that the new file can need. Reads no more than the header.
    fn space(&self, from: &Path) -> io::Result<Result<u64, W>>;
    fn write(&self, from: &Path, to: &mut File) -> io::Result<Result<(), W>>;
}

/// Why a file is as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LeftAlone<W> {
    /// Of the one that writes the files.
    Refused(W),
    /// Outside of the library folder.
    Linked,
    /// In a locked study.
    Locked,
    /// Missing, or not what was imported.
    Damaged,
    /// The new one did not hold exactly the same.
    NotTheSame,
    /// Somebody else changed or deleted it meanwhile.
    Changed,
    Failed(io::ErrorKind),
}

/// What became of the files.
#[derive(Clone, Debug)]
pub struct RecodeReport<W> {
    pub done: usize,
    /// Bytes of the files that were done, before and after.
    pub before: u64,
    pub after: u64,
    pub left: Vec<(ImageId, LeftAlone<W>)>,
    /// It was cancelled, or the disk is full. What was done until then is complete.
    pub stopped: Option<RecodeStopped>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecodeStopped {
    Cancelled,
    DiskFull,
}

/// Of one file.
enum One<W> {
    Done { before: u64, after: u64 },
    Left(LeftAlone<W>),
    Full,
}

pub(crate) fn run<W: Send>(
    library: &Inner,
    images: &[ImageId],
    min_free: u64,
    how: &dyn Recoder<W>,
    cancel: &AtomicBool,
    progress: &(dyn Fn(usize) + Sync),
) -> Result<RecodeReport<W>> {
    let (next, ended) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let stop = AtomicBool::new(false);
    let report = Mutex::new(RecodeReport {
        done: 0,
        before: 0,
        after: 0,
        left: Vec::new(),
        stopped: None,
    });
    let failed: Mutex<Option<Error>> = Mutex::new(None);
    let work = || {
        loop {
            if cancel.load(Ordering::Relaxed) {
                lock(&report)
                    .stopped
                    .get_or_insert(RecodeStopped::Cancelled);
                return;
            }
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let Some(image) = images.get(next.fetch_add(1, Ordering::Relaxed)) else {
                return;
            };
            match one(library, *image, min_free, how) {
                Ok(One::Done { before, after }) => {
                    let mut report = lock(&report);
                    report.done += 1;
                    report.before += before;
                    report.after += after;
                }
                Ok(One::Left(why)) => lock(&report).left.push((*image, why)),
                Ok(One::Full) => {
                    stop.store(true, Ordering::Relaxed);
                    lock(&report).stopped.get_or_insert(RecodeStopped::DiskFull);
                }
                Err(e) => {
                    stop.store(true, Ordering::Relaxed);
                    lock(&failed).get_or_insert(e);
                }
            }
            let ended = ended.fetch_add(1, Ordering::Relaxed) + 1;
            progress(ended);
            if ended.is_multiple_of(SWEEP) {
                let _ = library.sweep();
            }
        }
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = (cores / 2).clamp(1, MOST_WORKERS).min(images.len());
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(work);
        }
        work();
    });
    // What cannot be removed now stays in the journal.
    let _ = library.sweep();
    match failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(e) => Err(e),
        None => Ok(report.into_inner().unwrap_or_else(|e| e.into_inner())),
    }
}

/// The file of an image, and whether its study is locked.
fn look_up(library: &Inner, image: ImageId) -> Result<Option<(Existing, bool)>> {
    let db = library.read();
    let mut query = db.prepare_cached(
        "SELECT i.study, ifnull(i.file, i.id), i.path, i.size, i.hash, i.modified,
            EXISTS (SELECT 1 FROM study o WHERE o.locked
                AND (o.id = s.id OR o.id = s.merged_root))
         FROM image i JOIN study s ON s.id = i.study WHERE i.id = ?1",
    )?;
    let found = query.query_row([image], |r| {
        let existing = Existing {
            image,
            study: r.get(0)?,
            file: r.get(1)?,
            path: r.get(2)?,
            size: r.get::<_, i64>(3)? as u64,
            hash: r.get(4)?,
            modified: r.get(5)?,
        };
        Ok((existing, r.get(6)?))
    });
    Ok(found.optional()?)
}

fn one<W>(library: &Inner, image: ImageId, min_free: u64, how: &dyn Recoder<W>) -> Result<One<W>> {
    let left = |why| Ok(One::Left(why));
    let Some((old, locked)) = look_up(library, image)? else {
        return left(LeftAlone::Changed);
    };
    if old.path.is_some() {
        return left(LeftAlone::Linked);
    }
    if locked {
        return left(LeftAlone::Locked);
    }
    let from = library.existing_path(&old);
    let space = match how.space(&from) {
        Ok(Ok(space)) => space,
        Ok(Err(why)) => return left(LeftAlone::Refused(why)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return left(LeftAlone::Damaged),
        Err(e) => return left(LeftAlone::Failed(e.kind())),
    };
    // Of old libraries the hash is not known. They are compared by size only.
    let intact = match &old.hash {
        Some(hash) => content::hash(&from).map(|now| now == *hash),
        None => from.metadata().map(|m| m.len() == old.size),
    };
    if !intact.unwrap_or(false) {
        return left(LeftAlone::Damaged);
    }
    let room = |library: &Inner| {
        let free = library.fs.available_space(&library.root);
        free.is_ok_and(|free| free < min_free.saturating_add(space))
    };
    if room(library) {
        // What is replaced already may be enough.
        let _ = library.sweep();
        if room(library) {
            return Ok(One::Full);
        }
    }
    let id = library.take_id()?;
    let done = replace(library, &old, &from, id, how);
    library.release(id);
    done
}

fn replace<W>(
    library: &Inner,
    old: &Existing,
    from: &Path,
    id: FileId,
    how: &dyn Recoder<W>,
) -> Result<One<W>> {
    let part = library.part_path(id);
    let written = File::create_new(&part).and_then(|mut to| {
        let written = how.write(from, &mut to)?;
        to.sync_all()?;
        Ok(written)
    });
    // Nothing points to it yet, and the journal has it.
    let give_up = |why| {
        let _ = library.fs.remove(&part);
        Ok(One::Left(why))
    };
    match written {
        Ok(Ok(())) => {}
        Ok(Err(why)) => return give_up(LeftAlone::Refused(why)),
        Err(e) => {
            let left = give_up(LeftAlone::Failed(e.kind()));
            return if is_disk_full(&e) {
                Ok(One::Full)
            } else {
                left
            };
        }
    }
    let same = compare::difference(from, &part).is_none();
    let Some(parsed) = parse::parse(&part).ok().filter(|_| same) else {
        return give_up(LeftAlone::NotTheSame);
    };
    let read = |e: io::Error| Error::io("read a stored file")(e);
    let (after, hash) = (
        part.metadata().map_err(read)?.len(),
        content::hash(&part).map_err(read)?,
    );
    library.move_in(&part, crate::inner::IMAGES, id)?;
    library.will_replace(old.file);
    let swapped = library.write(|tx| {
        // Nobody may have changed it meanwhile. That the image is still in the same place is
        // so by the comparison.
        let new = tx.execute(
            "UPDATE image SET file = ?2, size = ?3, hash = ?4, transfer_syntax = ?5
             WHERE id = ?1 AND ifnull(file, id) = ?6 AND path IS NULL AND size = ?7
                AND hash IS ?8
                AND NOT EXISTS (SELECT 1 FROM study o JOIN study s ON s.id = image.study
                    WHERE o.locked AND (o.id = s.id OR o.id = s.merged_root))",
            params![
                old.image,
                id,
                after as i64,
                hash,
                parsed.transfer_syntax,
                old.file,
                old.size as i64,
                old.hash,
            ],
        )?;
        if new > 0 {
            tx.execute("DELETE FROM pending WHERE id = ?1", [id])?;
            tx.execute("INSERT OR IGNORE INTO pending (id) VALUES (?1)", [old.file])?;
        }
        Ok(new > 0)
    });
    if !matches!(swapped, Ok(true)) {
        library.was_not_replaced(old.file);
    }
    Ok(if swapped? {
        One::Done {
            before: old.size,
            after,
        }
    } else {
        One::Left(LeftAlone::Changed)
    })
}
