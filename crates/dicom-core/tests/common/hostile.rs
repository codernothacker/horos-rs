//! Data that lies, for the tests of every crate that reads DICOM data. The
//! other crates include this file by its path.
//!
//! An overflow of the stack or a failed allocation ends the process, so the
//! tests run in a child process: see [`in_child`].

#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub const EXPLICIT: &str = "1.2.840.10008.1.2.1";
pub const IMPLICIT: &str = "1.2.840.10008.1.2";
pub const RLE: &str = "1.2.840.10008.1.2.5";
pub const JPEG: &str = "1.2.840.10008.1.2.4.70";
const ALMOST_4_GIB: u32 = 0xFFFF_FFF0;
const OPEN: u32 = u32::MAX;
/// More than one data set may have.
const TOO_MANY: usize = (1 << 23) + 10;

// ------------------------------------------------------------- memory

/// Largest single allocation since it was set to 0.
static LARGEST: AtomicUsize = AtomicUsize::new(0);

/// To be the global allocator of a test.
pub struct Watch;

// SAFETY: every call is passed on unchanged to the system allocator.
unsafe impl GlobalAlloc for Watch {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: as promised by the caller.
        unsafe { System.dealloc(p, layout) }
    }
}

/// What one allocation may have for an input of this size: buffers of a fixed
/// size, and vectors that grow with the input.
pub fn enough(input: usize) -> usize {
    (16 << 20) + 8 * input
}

/// Call `f`, and fail when it allocates more than `limit` at once.
#[track_caller]
pub fn limited<T>(name: &str, limit: usize, f: impl FnOnce() -> T) -> T {
    LARGEST.store(0, Ordering::Relaxed);
    let out = f();
    let largest = LARGEST.load(Ordering::Relaxed);
    assert!(largest <= limit, "{name}: {largest} bytes, not {limit}");
    out
}

// ------------------------------------------------------------ process

/// Run an ignored test of this program in a process of its own.
#[track_caller]
pub fn in_child(test: &str) {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    let out = command
        .args([test, "--exact", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let errors = String::from_utf8_lossy(&out.stderr);
    let end = |s: &str| {
        let lines: Vec<_> = s.lines().collect();
        lines[lines.len().saturating_sub(15)..].join("\n")
    };
    let ok = out.status.success() && text.contains("1 passed");
    assert!(ok, "{}\n{}\n{}", out.status, end(&text), end(&errors));
    println!("{}", end(&text));
}

/// Longest time for one file. All need seconds. This finds work that grows with
/// the square of the size, which needs hours, and not a busy computer.
const LONGEST: Duration = Duration::from_secs(120);

/// Try `f` on every hostile file, or on those that `VIEWER_HOSTILE` is part of
/// the name of.
pub fn each_case(mut f: impl FnMut(&str, &[u8])) {
    let only = std::env::var("VIEWER_HOSTILE").unwrap_or_default();
    for (name, make) in cases().into_iter().filter(|c| c.0.contains(&only)) {
        let bytes = make();
        // Printed before, to tell which one ended the process.
        println!("{name}, {} bytes", bytes.len());
        let start = Instant::now();
        limited(name, enough(bytes.len()), || f(name, &bytes));
        let took = start.elapsed();
        assert!(took < LONGEST, "{name} took {took:?}");
    }
}

// -------------------------------------------------------------- files

/// An explicit VR element, with a 32-bit length for the VRs used here.
pub fn long(tag: u32, vr: &[u8; 2], len: u32) -> Vec<u8> {
    let mut out = tag_bytes(tag).to_vec();
    out.extend(vr);
    out.extend([0, 0]);
    out.extend(len.to_le_bytes());
    out
}

pub fn short(tag: u32, vr: &[u8; 2], value: &[u8]) -> Vec<u8> {
    let mut out = tag_bytes(tag).to_vec();
    out.extend(vr);
    out.extend((value.len() as u16).to_le_bytes());
    out.extend(value);
    out
}

/// An implicit VR element, an item or a delimiter.
pub fn plain(tag: u32, len: u32) -> Vec<u8> {
    let mut out = tag_bytes(tag).to_vec();
    out.extend(len.to_le_bytes());
    out
}

fn tag_bytes(tag: u32) -> [u8; 4] {
    let [a, b, c, d] = tag.to_be_bytes();
    [b, a, d, c]
}

pub const ITEM: u32 = 0xFFFE_E000;
pub const ITEM_END: u32 = 0xFFFE_E00D;
pub const SEQUENCE_END: u32 = 0xFFFE_E0DD;

/// A file with this data set, which has to include the identity.
pub fn file(syntax: &str, data_set: &[u8]) -> Vec<u8> {
    let mut out = vec![0; 128];
    out.extend(b"DICM");
    out.extend(meta(syntax));
    out.extend(data_set);
    out
}

fn meta(syntax: &str) -> Vec<u8> {
    let mut syntax = syntax.as_bytes().to_vec();
    if syntax.len() % 2 == 1 {
        syntax.push(0);
    }
    [
        short(0x0002_0002, b"UI", b"1.2.840.10008.5.1.4.1.1.7\0"),
        short(0x0002_0003, b"UI", b"1.2.3.4\0"),
        short(0x0002_0010, b"UI", &syntax),
    ]
    .concat()
}

/// What an object needs to be stored. All are the same one.
pub fn identity() -> Vec<u8> {
    [
        short(0x0008_0016, b"UI", b"1.2.840.10008.5.1.4.1.1.7\0"),
        short(0x0008_0018, b"UI", b"1.2.3.4\0"),
        short(0x0010_0010, b"PN", b"Test"),
        short(0x0020_000D, b"UI", b"1.2.3\0"),
        short(0x0020_000E, b"UI", b"1.2.3.5\0"),
    ]
    .concat()
}

fn implicit_identity() -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, value) in [
        (0x0008_0016, &b"1.2.840.10008.5.1.4.1.1.7\0"[..]),
        (0x0008_0018, b"1.2.3.4\0"),
        (0x0020_000D, b"1.2.3\0"),
        (0x0020_000E, b"1.2.3.5\0"),
    ] {
        out.extend(plain(tag, value.len() as u32));
        out.extend(value);
    }
    out
}

/// Pixels of 16 bits, or 8.
pub fn image(rows: u16, columns: u16, frames: &str, bits: u16) -> Vec<u8> {
    let us = |tag, v: u16| short(tag, b"US", &v.to_le_bytes());
    let mut frames = frames.as_bytes().to_vec();
    if frames.len() % 2 == 1 {
        frames.push(b' ');
    }
    [
        us(0x0028_0002, 1),
        short(0x0028_0004, b"CS", b"MONOCHROME2 "),
        short(0x0028_0008, b"IS", &frames),
        us(0x0028_0010, rows),
        us(0x0028_0011, columns),
        us(0x0028_0100, bits),
        us(0x0028_0101, bits),
        us(0x0028_0102, bits - 1),
        us(0x0028_0103, 0),
    ]
    .concat()
}

/// A file that is fine, with 4 x 4 pixels.
pub fn good() -> Vec<u8> {
    let pixels = [long(0x7FE0_0010, b"OW", 32), vec![1; 32]].concat();
    let set = [identity(), image(4, 4, "1", 16), pixels];
    file(EXPLICIT, &set.concat())
}

/// `depth` sequences in each other, every one with this start.
pub fn nested(start: &[u8], depth: usize) -> Vec<u8> {
    [start, &plain(ITEM, OPEN)].concat().repeat(depth)
}

/// The same with an end for each.
pub fn closed(start: &[u8], depth: usize) -> Vec<u8> {
    let ends = [plain(ITEM_END, 0), plain(SEQUENCE_END, 0)].concat();
    [nested(start, depth), ends.repeat(depth)].concat()
}

type Case = (&'static str, Box<dyn Fn() -> Vec<u8>>);

const SQ: u32 = 0x0040_A730;
const PRIVATE: u32 = 0x0009_1010;

pub fn cases() -> Vec<Case> {
    fn explicit(rest: Vec<u8>) -> Vec<u8> {
        file(EXPLICIT, &[identity(), rest].concat())
    }
    fn implicit(rest: Vec<u8>) -> Vec<u8> {
        file(IMPLICIT, &[implicit_identity(), rest].concat())
    }
    fn encapsulated(syntax: &str, head: Vec<u8>, items: Vec<u8>) -> Vec<u8> {
        let set = [identity(), head, long(0x7FE0_0010, b"OB", OPEN), items];
        file(syntax, &set.concat())
    }
    fn case(name: &'static str, make: impl Fn() -> Vec<u8> + 'static) -> Case {
        (name, Box::new(make))
    }
    let in_item = |rest: Vec<u8>| [long(SQ, b"SQ", OPEN), plain(ITEM, OPEN), rest].concat();
    vec![
        // Claims of 4 GiB.
        case("claim: meta", || {
            let mut out = good();
            out.splice(132..132, long(0x0002_0001, b"OB", ALMOST_4_GIB));
            out
        }),
        case("claim: transfer syntax", || {
            let mut out = vec![0; 128];
            out.extend(b"DICM");
            out.extend(long(0x0002_0010, b"UN", ALMOST_4_GIB));
            out.extend(identity());
            out
        }),
        case("claim: bytes", || {
            explicit(long(0x0040_A123, b"OB", ALMOST_4_GIB))
        }),
        case("claim: UN", || {
            explicit(long(0x0040_A730, b"UN", ALMOST_4_GIB))
        }),
        case("claim: unknown VR", || {
            explicit(long(0x0040_A123, b"ZZ", ALMOST_4_GIB))
        }),
        case("claim: implicit", || {
            implicit(plain(0x0040_A123, ALMOST_4_GIB))
        }),
        case("claim: sequence", || {
            explicit([long(SQ, b"SQ", ALMOST_4_GIB), plain(ITEM, 0)].concat())
        }),
        case("claim: item", || {
            explicit([long(SQ, b"SQ", OPEN), plain(ITEM, ALMOST_4_GIB)].concat())
        }),
        case("claim: in an item", move || {
            explicit(in_item(long(0x0040_A123, b"UT", ALMOST_4_GIB)))
        }),
        case("claim: more than its item", move || {
            let inner = long(0x0040_A123, b"UT", 1000);
            let item = plain(ITEM, inner.len() as u32);
            explicit([long(SQ, b"SQ", OPEN), item, inner, vec![0; 2000]].concat())
        }),
        case("claim: pixels", || {
            let pixels = long(0x7FE0_0010, b"OW", ALMOST_4_GIB);
            explicit([image(65535, 65535, "1", 16), pixels].concat())
        }),
        case("claim: offset table", || {
            encapsulated(RLE, image(4, 4, "1", 16), plain(ITEM, ALMOST_4_GIB))
        }),
        case("claim: fragment", || {
            let items = [plain(ITEM, 0), plain(ITEM, ALMOST_4_GIB)].concat();
            encapsulated(RLE, image(4, 4, "1", 16), items)
        }),
        case("claim: size of a compressed image", || {
            let items = [plain(ITEM, 0), plain(ITEM, 100), vec![0; 100]].concat();
            encapsulated(JPEG, image(65535, 65535, "2000000000", 16), items)
        }),
        case("claim: 2 GiB of compressed frames", || {
            let items = [plain(ITEM, 0), plain(ITEM, 100), vec![0; 100]].concat();
            encapsulated(RLE, image(16384, 16384, "4", 16), items)
        }),
        case("claim: frames", || {
            let pixels = [long(0x7FE0_0010, b"OW", 32), vec![1; 32]].concat();
            explicit([image(4, 4, "2147483647", 16), pixels].concat())
        }),
        case("claim: icon", || {
            let icon = [
                long(0x7FE0_0010, b"OB", OPEN),
                plain(ITEM, 0),
                plain(ITEM, ALMOST_4_GIB),
            ];
            let start = [long(0x0088_0200, b"SQ", OPEN), plain(ITEM, OPEN)].concat();
            explicit([start, icon.concat()].concat())
        }),
        // Nesting. The stack of a thread is often 2 MiB.
        case("deep: open", || {
            explicit(nested(&long(SQ, b"SQ", OPEN), 100_000))
        }),
        case("deep: closed", || {
            explicit(closed(&long(SQ, b"SQ", OPEN), 100_000))
        }),
        case("deep: implicit", || {
            implicit(closed(&plain(SQ, OPEN), 100_000))
        }),
        case("deep: UN", || {
            explicit(
                closed(&plain_un_start(), 1)
                    .into_iter()
                    .chain(deep_un())
                    .collect(),
            )
        }),
        case("deep: UN of known sequences", || {
            let inner = closed(&plain(SQ, OPEN), 100_000);
            explicit([long(SQ, b"UN", inner.len() as u32), inner].concat())
        }),
        case("deep: UN, explicit inside", || {
            explicit(closed(&long(PRIVATE, b"UN", OPEN), 100_000))
        }),
        case("deep: lengths that overlap", || {
            let start = [long(SQ, b"SQ", 0x00FF_FFFF), plain(ITEM, 0x00FF_FFF0)].concat();
            explicit([start.repeat(100_000), vec![0; 0x0100_0000]].concat())
        }),
        case("deep: in the meta group", || {
            let mut out = vec![0; 128];
            out.extend(b"DICM");
            out.extend(meta(EXPLICIT));
            out.extend(nested(&long(0x0002_0102, b"SQ", OPEN), 100_000));
            out
        }),
        // Sequences without an end.
        case("endless: items", || {
            explicit([long(SQ, b"SQ", OPEN), plain(ITEM, 0).repeat(TOO_MANY)].concat())
        }),
        case("endless: private items", || {
            explicit([long(PRIVATE, b"UN", OPEN), plain(ITEM, 0).repeat(TOO_MANY)].concat())
        }),
        case("endless: fragments", || {
            let items = plain(ITEM, 0).repeat(TOO_MANY);
            encapsulated(RLE, image(4, 4, "2", 16), items)
        }),
        case("endless: elements in an item", move || {
            explicit(in_item(short(0x0040_A123, b"LO", b"").repeat(TOO_MANY)))
        }),
        // Many tiny elements.
        case("tiny: elements", || {
            explicit(short(0x0040_A123, b"LO", b"").repeat(TOO_MANY))
        }),
        case("tiny: different elements", || {
            let tags = (0..TOO_MANY as u32).map(|i| 0x0041_0001 + i);
            explicit(tags.flat_map(|t| short(t, b"LO", b"")).collect())
        }),
        case("tiny: implicit", || {
            implicit(plain(0x0040_A123, 0).repeat(TOO_MANY))
        }),
        case("tiny: meta", || {
            let mut out = good();
            let many = short(0x0002_0016, b"AE", b"").repeat(TOO_MANY);
            out.splice(132..132, many);
            out
        }),
        // Both ways to read each of these have to be tried, and the first one
        // fails only at the end of the file.
        case("again: UN", || {
            // An implicit reader sees another length in each of these values
            // and goes on within the next one.
            let start = [long(PRIVATE, b"UN", OPEN), plain(ITEM, OPEN)].concat();
            let ends = [plain(ITEM_END, 0), plain(SEQUENCE_END, 0)].concat();
            let lands = 0x424F - 4;
            let value = long(0x0009_1011, b"OB", lands + 8);
            let size = (start.len() + value.len() + ends.len()) as u32 + lands + 8;
            let jump = plain(0x0009_1012, size - 8);
            let one = [start, value, vec![1; lands as usize], jump, ends].concat();
            let before_tiny = (20 + 12 + lands - 12) as usize;
            let tiny = plain(0x0009_1012, 0).repeat(2_500_000);
            let rest = long(0x0011_1011, b"OB", (before_tiny + tiny.len()) as u32);
            let rest = [rest, vec![1; before_tiny], tiny].concat();
            explicit([one.repeat(1200), rest].concat())
        }),
        case("again: zeros", || {
            // Perhaps padding, but not up to the end.
            explicit([vec![0; 40 << 20], vec![1; 12]].concat())
        }),
    ]
}

fn plain_un_start() -> Vec<u8> {
    long(PRIVATE, b"UN", OPEN)
}

/// UN of undefined length holds implicit VR data (PS3.5 6.2.2).
fn deep_un() -> Vec<u8> {
    let inner = closed(&plain(0x0009_1011, OPEN), 100_000);
    let ends = [plain(ITEM_END, 0), plain(SEQUENCE_END, 0)].concat();
    [plain_un_start(), plain(ITEM, OPEN), inner, ends].concat()
}

// ---------------------------------------------------------- mutations

/// Files of the corpus up to this size, or none without `VIEWER_CORPUS`.
pub fn corpus(largest: u64) -> Vec<Vec<u8>> {
    fn collect(folder: &Path, largest: u64, out: &mut Vec<std::path::PathBuf>) {
        for entry in folder.read_dir().unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                collect(&path, largest, out);
            } else if entry.metadata().unwrap().len() <= largest {
                out.push(path);
            }
        }
    }
    let Some(corpus) = std::env::var_os("VIEWER_CORPUS") else {
        println!("VIEWER_CORPUS is not set: only generated files");
        return Vec::new();
    };
    let mut paths = Vec::new();
    collect(&Path::new(&corpus).join("data"), largest, &mut paths);
    paths.sort();
    paths.iter().map(|p| std::fs::read(p).unwrap()).collect()
}

/// Small xorshift generator, so that failures can be repeated.
pub struct Random(u64);

impl Random {
    pub fn new() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }

    /// Damage a file as headers are damaged: mostly near the start, with
    /// lengths that are far too large, and with parts repeated or gone.
    pub fn mutate(&mut self, bytes: &mut Vec<u8>, other: &[u8]) {
        for _ in 0..1 + self.below(4) {
            if bytes.is_empty() {
                return;
            }
            let near = [bytes.len(), bytes.len().min(400), bytes.len().min(4000)];
            let within = near[self.below(3)];
            let at = self.below(within);
            let some = self.below(64).min(bytes.len() - at);
            match self.below(8) {
                0 => bytes[at] ^= 1 << self.below(8),
                1 => bytes[at] = [0, 0x7F, 0xFF, 0xFE][self.below(4)],
                2 | 3 => {
                    let length = [u32::MAX, ALMOST_4_GIB, 0x7FFF_FFFF, 0x0010_0000];
                    let new = length[self.below(4)].to_le_bytes();
                    let end = (at + 4).min(bytes.len());
                    bytes[at..end].copy_from_slice(&new[..end - at]);
                }
                4 => bytes.truncate(at),
                5 => drop(bytes.drain(at..at + some)),
                6 => {
                    let part = bytes[at..at + some].to_vec();
                    let times = 1 + self.below(200);
                    bytes.splice(at..at, part.repeat(times));
                }
                _ => {
                    let from = self.below(other.len());
                    let to = (from + some).min(other.len());
                    bytes.splice(at..at, other[from..to].iter().copied());
                }
            }
        }
    }
}

/// Call `f` with `count` damaged copies of the files.
pub fn mutations(files: &[Vec<u8>], count: usize, mut f: impl FnMut(usize, &[u8])) {
    let mut random = Random::new();
    let start = Instant::now();
    for n in 0..count {
        let mut bytes = files[n % files.len()].clone();
        let other = random.below(files.len());
        random.mutate(&mut bytes, &files[other]);
        f(n, &bytes);
    }
    println!(
        "{count} damaged copies of {} files in {:.1} s",
        files.len(),
        start.elapsed().as_secs_f64()
    );
}

/// Two versions of one object. What is a sequence in one is a value of an
/// unknown kind in the other, and the other way round in the next level.
pub fn alternating(levels: usize) -> [Vec<u8>; 2] {
    let one = |first: usize| {
        let is_open = |level: usize| (level + first).is_multiple_of(2);
        let mut sizes = vec![0u32; levels + 1];
        for level in (0..levels).rev() {
            sizes[level] = sizes[level + 1] + if is_open(level) { 32 } else { 24 };
        }
        let mut set = implicit_identity();
        // Before the identifiers of study and series, in order of tags.
        let rest = set.split_off(set.len() - 2 * (8 + 8) + 2);
        let mut inner = Vec::new();
        for (level, size) in sizes[..levels].iter().enumerate() {
            let len = if is_open(level) { OPEN } else { size - 8 };
            inner.extend(plain(PRIVATE, len));
            inner.extend(plain(ITEM, OPEN));
        }
        for level in (0..levels).rev() {
            inner.extend(plain(ITEM_END, 0));
            if is_open(level) {
                inner.extend(plain(SEQUENCE_END, 0));
            }
        }
        set.extend(inner);
        set.extend(rest);
        file(IMPLICIT, &set)
    };
    [one(0), one(1)]
}
