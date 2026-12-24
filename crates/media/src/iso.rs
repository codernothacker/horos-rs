//! Writes an ISO 9660 image, level 1, as PS3.12 Annex F wants it: names of
//! eight characters, no extension for DICOM files, version 1, no Joliet and
//! no Rock Ridge.

use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};

pub(crate) const SECTOR: u64 = 2048;
/// Sectors before the path tables: the system area, the descriptor of the
/// volume and the end of the descriptors.
const START: u64 = 18;
/// The root is level 1.
const MAX_LEVELS: usize = 8;

/// A file for the image: its name with `/` between the parts, and its size.
pub(crate) struct Entry {
    pub name: String,
    pub size: u64,
}

#[derive(Default)]
struct Folder {
    name: String,
    parent: usize,
    folders: Vec<usize>,
    files: Vec<usize>,
    sector: u32,
    size: u32,
}

/// Where everything goes. All sizes have to be known before.
pub(crate) struct Plan {
    /// In the order of the path table; the root is the first.
    folders: Vec<Folder>,
    files: Vec<File>,
    /// Size of one path table.
    table: u32,
    sectors: u32,
    time: Time,
}

struct File {
    /// Without the version.
    name: String,
    size: u32,
    sector: u32,
}

fn sectors(bytes: u64) -> u64 {
    bytes.div_ceil(SECTOR)
}

/// Eight characters, and an extension only for the text file.
fn is_level_1(name: &str) -> bool {
    let ok = |s: &str| {
        let allowed = |b: u8| matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'_');
        s.bytes().all(allowed)
    };
    let (stem, extension) = name.split_once('.').unwrap_or((name, ""));
    !stem.is_empty() && stem.len() <= 8 && extension.len() <= 3 && ok(stem) && ok(extension)
}

/// As ISO 9660 sorts names: shorter ones as if filled with spaces, first the
/// name and then the extension.
fn order(name: &str) -> (String, String) {
    let (stem, extension) = name.split_once('.').unwrap_or((name, ""));
    (format!("{stem:8}"), format!("{extension:3}"))
}

/// The dot belongs to every file name.
fn identifier(name: &str) -> String {
    match name.contains('.') {
        true => format!("{name};1"),
        false => format!("{name}.;1"),
    }
}

/// Length of a directory record.
fn record_len(identifier: usize) -> u64 {
    (33 + identifier as u64).next_multiple_of(2)
}

impl Plan {
    pub fn new(entries: &[Entry], now: SystemTime) -> Result<Self> {
        let limit = |text| Err(Error::Limit(text));
        let mut folders = vec![Folder::default()];
        let mut by_name = std::collections::HashMap::new();
        let mut files = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let parts: Vec<_> = entry.name.split('/').collect();
            // An image of level 1 has one extent for a file.
            let Ok(size) = u32::try_from(entry.size) else {
                return limit("a file of 4 GiB or more does not fit into an ISO image");
            };
            if parts.len() > MAX_LEVELS || !parts.iter().all(|p| is_level_1(p)) {
                return limit("a name does not fit into an ISO image");
            }
            let (name, path) = parts.split_last().expect("a name has a part");
            let mut at = 0;
            for part in path {
                let next = folders.len();
                let new = *by_name.entry((at, (*part).to_owned())).or_insert(next);
                if new == next {
                    folders.push(Folder {
                        name: (*part).to_owned(),
                        parent: at,
                        ..Folder::default()
                    });
                    folders[at].folders.push(next);
                }
                at = new;
            }
            folders[at].files.push(index);
            files.push(File {
                name: (*name).to_owned(),
                size,
                sector: 0,
            });
        }
        // The path table wants the levels one after the other, and in each
        // the order of the parents and then of the names.
        let mut sorted = vec![0];
        let mut done = 0;
        while let Some(at) = sorted.get(done).copied() {
            let mut inner = std::mem::take(&mut folders[at].folders);
            inner.sort_by_key(|f| order(&folders[*f].name));
            sorted.extend(&inner);
            folders[at].folders = inner;
            folders[at].files.sort_by_key(|f| order(&files[*f].name));
            done += 1;
        }
        if folders.len() > usize::from(u16::MAX) {
            return limit("there are too many folders for an ISO image");
        }
        let mut place = vec![0; folders.len()];
        for (new, old) in sorted.iter().enumerate() {
            place[*old] = new;
        }
        let mut old: Vec<_> = folders.into_iter().map(Some).collect();
        let mut folders: Vec<_> = sorted
            .iter()
            .map(|i| old[*i].take().expect("each folder once"))
            .collect();
        for folder in &mut folders {
            folder.parent = place[folder.parent];
            folder.folders.iter_mut().for_each(|f| *f = place[*f]);
        }

        let table: u64 = folders
            .iter()
            .map(|f| (8 + f.name.len().max(1) as u64).next_multiple_of(2))
            .sum();
        let mut next = START + 2 * sectors(table);
        for at in 0..folders.len() {
            let names = folders[at].folders.iter().map(|f| folders[*f].name.len());
            let names = names.chain(
                folders[at]
                    .files
                    .iter()
                    .map(|f| identifier(&files[*f].name).len()),
            );
            // A record never crosses the end of a sector.
            let mut size = 2 * record_len(1);
            for name in names {
                let len = record_len(name);
                if size % SECTOR + len > SECTOR {
                    size = size.next_multiple_of(SECTOR);
                }
                size += len;
            }
            let count = sectors(size);
            let Ok(size) = u32::try_from(count * SECTOR) else {
                return limit("a folder is too large for an ISO image");
            };
            folders[at].size = size;
            folders[at].sector = next as u32;
            next += count;
        }
        for file in &mut files {
            // An empty file has no sectors, but its place must be inside.
            file.sector = next as u32;
            next += sectors(file.size.into());
            if next > u64::from(u32::MAX) {
                return limit("the ISO image would be too large");
            }
        }
        Ok(Self {
            folders,
            files,
            table: table as u32,
            sectors: next as u32,
            time: Time::new(now),
        })
    }

    /// Size of the image.
    pub fn size(&self) -> u64 {
        u64::from(self.sectors) * SECTOR
    }

    /// Where a file starts in the image.
    pub fn offset(&self, file: usize) -> u64 {
        u64::from(self.files[file].sector) * SECTOR
    }

    /// Everything before the first file.
    pub fn write_start(&self, label: &str, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(&[0; 16 * SECTOR as usize])?;
        out.write_all(&self.volume(label))?;
        let mut end = vec![0; SECTOR as usize];
        end[0] = 255;
        end[1..6].copy_from_slice(b"CD001");
        end[6] = 1;
        out.write_all(&end)?;
        for big in [false, true] {
            let mut table = Vec::with_capacity(self.table as usize);
            for folder in &self.folders {
                let name = folder.name.as_bytes();
                let name = if name.is_empty() { &[0][..] } else { name };
                table.extend([name.len() as u8, 0]);
                let parent = folder.parent as u16 + 1;
                if big {
                    table.extend(folder.sector.to_be_bytes());
                    table.extend(parent.to_be_bytes());
                } else {
                    table.extend(folder.sector.to_le_bytes());
                    table.extend(parent.to_le_bytes());
                }
                table.extend(name);
                if name.len() % 2 == 1 {
                    table.push(0);
                }
            }
            write_padded(out, &table)?;
        }
        for folder in &self.folders {
            write_padded(out, &self.folder(folder))?;
        }
        Ok(())
    }

    fn folder(&self, folder: &Folder) -> Vec<u8> {
        let mut out = Vec::with_capacity(folder.size as usize);
        let parent = &self.folders[folder.parent];
        self.record(&mut out, &[0], folder.sector, folder.size, true);
        self.record(&mut out, &[1], parent.sector, parent.size, true);
        // Folders and files in one order.
        let folders = folder.folders.iter().map(|f| {
            let f = &self.folders[*f];
            (order(&f.name), f.name.clone(), f.sector, f.size, true)
        });
        let files = folder.files.iter().map(|f| {
            let f = &self.files[*f];
            (order(&f.name), identifier(&f.name), f.sector, f.size, false)
        });
        let mut all: Vec<_> = folders.chain(files).collect();
        all.sort();
        for (_, name, sector, size, is_folder) in all {
            self.record(&mut out, name.as_bytes(), sector, size, is_folder);
        }
        out
    }

    fn record(&self, out: &mut Vec<u8>, name: &[u8], sector: u32, size: u32, is_folder: bool) {
        let len = record_len(name.len()) as usize;
        let sector_size = SECTOR as usize;
        if out.len() % sector_size + len > sector_size {
            out.resize(out.len().next_multiple_of(sector_size), 0);
        }
        let end = out.len() + len;
        out.extend([len as u8, 0]);
        out.extend(both(sector));
        out.extend(both(size));
        out.extend(self.time.short());
        out.extend([if is_folder { 2 } else { 0 }, 0, 0]);
        out.extend(both_short(1));
        out.push(name.len() as u8);
        out.extend(name);
        out.resize(end, 0);
    }

    fn volume(&self, label: &str) -> Vec<u8> {
        let mut out = vec![1];
        out.extend(b"CD001");
        out.extend([1, 0]);
        let text = |out: &mut Vec<u8>, value: &str, len: usize| {
            out.extend(value.bytes().chain(std::iter::repeat(b' ')).take(len));
        };
        text(&mut out, "", 32);
        text(&mut out, label, 32);
        out.extend([0; 8]);
        out.extend(both(self.sectors));
        out.extend([0; 32]);
        out.extend(both_short(1));
        out.extend(both_short(1));
        out.extend(both_short(SECTOR as u16));
        out.extend(both(self.table));
        let second = START as u32 + sectors(self.table.into()) as u32;
        out.extend((START as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(second.to_be_bytes());
        out.extend([0; 4]);
        let root = &self.folders[0];
        self.record(&mut out, &[0], root.sector, root.size, true);
        // Set, publisher, preparer, application, copyright, abstract and
        // bibliography: nothing is said.
        text(&mut out, "", 4 * 128 + 3 * 37);
        out.extend(self.time.long());
        out.extend(self.time.long());
        for _ in 0..2 {
            out.extend([b'0'; 16]);
            out.push(0);
        }
        out.push(1);
        out.resize(SECTOR as usize, 0);
        out
    }
}

fn write_padded(out: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    out.write_all(bytes)?;
    write_padding(out, bytes.len() as u64)
}

/// Fill the last sector of something that long.
pub(crate) fn write_padding(out: &mut dyn Write, len: u64) -> io::Result<()> {
    let rest = len.next_multiple_of(SECTOR) - len;
    out.write_all(&[0; SECTOR as usize][..rest as usize])
}

fn both(v: u32) -> [u8; 8] {
    let ([a, b, c, d], [e, f, g, h]) = (v.to_le_bytes(), v.to_be_bytes());
    [a, b, c, d, e, f, g, h]
}

fn both_short(v: u16) -> [u8; 4] {
    let ([a, b], [c, d]) = (v.to_le_bytes(), v.to_be_bytes());
    [a, b, c, d]
}

/// A time in UTC.
struct Time {
    year: i64,
    /// Month, day, hour, minute, second.
    rest: [u8; 5],
}

impl Time {
    fn new(time: SystemTime) -> Self {
        let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
        let (days, second) = (seconds / 86400, seconds % 86400);
        // Years that start in March, so that a leap day is the last one.
        let shifted = days + 719_468;
        let era = shifted / 146_097;
        let day = shifted % 146_097;
        let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let date = day - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        Self {
            year: era * 400 + year + i64::from(month <= 2),
            rest: [month, date, second / 3600, second / 60 % 60, second % 60].map(|v| v as u8),
        }
    }

    fn short(&self) -> [u8; 7] {
        let [month, day, hour, minute, second] = self.rest;
        let year = (self.year - 1900).clamp(0, 255) as u8;
        [year, month, day, hour, minute, second, 0]
    }

    fn long(&self) -> Vec<u8> {
        let [month, day, hour, minute, second] = self.rest;
        let year = self.year;
        let text = format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}00");
        let mut out = text.into_bytes();
        out.push(0);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn times() {
        for (seconds, expected) in [
            (0, "1970010100000000"),
            (951_782_400, "2000022900000000"),
            (951_868_799, "2000022923595900"),
            (1_735_689_599, "2024123123595900"),
            (4_107_542_400, "2100030100000000"),
        ] {
            let time = Time::new(UNIX_EPOCH + Duration::from_secs(seconds));
            assert_eq!(time.long()[..16], *expected.as_bytes());
        }
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let plan = |name: &str, size| {
            let name = name.to_owned();
            Plan::new(&[Entry { name, size }], UNIX_EPOCH).is_ok()
        };
        assert!(plan("DICOM/A/B/C/D/E/F/I0000001", u64::from(u32::MAX)));
        assert!(!plan("DICOM/A/B/C/D/E/F/G/I0000001", 1));
        assert!(!plan("A", 1 << 32));
        for name in ["a", "123456789", "A.B.C", "A-B", "", "A//B", "A.HTML"] {
            assert!(!plan(name, 1), "{name}");
        }
    }

    /// More than 4 GiB in all, and more folders than fit in one sector.
    #[test]
    fn large_images() {
        let mut entries: Vec<_> = (0..6u64)
            .map(|i| Entry {
                name: format!("BIG{i}"),
                size: (1 << 30) + i,
            })
            .collect();
        entries.extend((0..3000).map(|i| Entry {
            name: format!("DICOM/P{i:07}/I0000001"),
            size: 0,
        }));
        let plan = Plan::new(&entries, UNIX_EPOCH).unwrap();
        assert!(plan.size() > 6 << 30);
        assert_eq!(plan.offset(5) - plan.offset(4), (1 << 30) + SECTOR);
        let mut out = Vec::new();
        plan.write_start("DICOM", &mut out).unwrap();
        assert_eq!(out.len() as u64, plan.offset(0));
        let at = 16 * SECTOR as usize;
        let sectors = u32::from_le_bytes(out[at + 80..at + 84].try_into().unwrap());
        assert_eq!(u64::from(sectors) * SECTOR, plan.size());
    }
}
