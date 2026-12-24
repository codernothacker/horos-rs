//! Small pictures of series, made on two threads of their own.

use crate::films;
use crate::tasks::lock;
use eframe::egui::{self, ColorImage, ViewportId};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};
use viewer_library::{FrameEntry, ImageId, Library, SeriesId, SeriesRow, Thumbnail};

/// A picture is made for the pixels it covers on the screen, so that nothing is lost in
/// scaling it again. The middle image is in here because an import can change it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    series: SeriesId,
    middle: (ImageId, u32),
    /// Of this very image, and not of the series, which can show another one.
    alone: bool,
    space: [u32; 2],
}

struct Made {
    image: ColorImage,
    note: Option<String>,
}

enum Picture {
    Waiting,
    Ready(egui::TextureHandle, Option<String>),
    /// Tried again after a while, because a file may only have been in use.
    Failed(Instant),
}

struct Entry {
    picture: Picture,
    /// Frame in which it was last asked for.
    used: u64,
}

struct Queue {
    /// The last one is made first, because it was asked for last.
    wanted: Vec<Key>,
    made: Vec<(Key, Option<Made>)>,
    library: Option<Library>,
    /// Counts how often all pictures were dropped. Pictures begun before are not taken.
    age: u64,
    closed: bool,
}

pub struct Thumbnails {
    pictures: HashMap<Key, Entry>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    clock: u64,
}

/// What there is to show for a series.
#[derive(Default)]
pub struct View<'a> {
    pub texture: Option<&'a egui::TextureHandle>,
    /// There will be no picture.
    pub failed: bool,
    /// Which image it is, when it is not the middle one.
    pub note: Option<&'a str>,
}

/// Bytes kept as textures. egui makes them, so they are not in the budget of the renderer.
/// These are 600 of the largest pictures of the library.
const KEEP: usize = 600 * 160 * 160 * 4;
const RETRY: Duration = Duration::from_secs(30);

impl Thumbnails {
    pub fn new(ctx: &egui::Context) -> std::io::Result<Self> {
        let queue = Arc::new((
            Mutex::new(Queue {
                wanted: Vec::new(),
                made: Vec::new(),
                library: None,
                age: 0,
                closed: false,
            }),
            Condvar::new(),
        ));
        for _ in 0..2 {
            let (queue, ctx) = (Arc::clone(&queue), ctx.clone());
            std::thread::Builder::new()
                .name("thumbnails".into())
                .spawn(move || make_thumbnails(&queue, &ctx))?;
        }
        Ok(Self {
            pictures: HashMap::new(),
            queue,
            clock: 0,
        })
    }

    pub fn set_library(&self, library: Library) {
        lock(&self.queue.0).library = Some(library);
        self.queue.1.notify_all();
    }

    /// Takes over what has been made. Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        self.clock += 1;
        let made = {
            let mut queue = lock(&self.queue.0);
            // Scrolled past before its turn came.
            let (pictures, clock) = (&mut self.pictures, self.clock);
            queue.wanted.retain(|key| {
                let seen = pictures.get(key).is_some_and(|e| e.used + 1 >= clock);
                if !seen {
                    pictures.remove(key);
                }
                seen
            });
            std::mem::take(&mut queue.made)
        };
        for (key, made) in made {
            let picture = match made {
                Some(made) => {
                    let texture = ctx.load_texture("thumbnail", made.image, Default::default());
                    Picture::Ready(texture, made.note)
                }
                None => Picture::Failed(Instant::now()),
            };
            let used = self.pictures.get(&key).map_or(self.clock, |e| e.used);
            self.pictures.insert(key, Entry { picture, used });
        }
        self.limit(KEEP);
    }

    /// Drops the pictures that were not shown for the longest time, but none that is visible.
    fn limit(&mut self, keep: usize) {
        let mut bytes = self.bytes();
        if bytes <= keep {
            return;
        }
        let mut old: Vec<(u64, Key)> = self.pictures.iter().map(|(k, e)| (e.used, *k)).collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (used, key) in old {
            if bytes <= keep / 4 * 3 || used + 1 >= self.clock {
                break;
            }
            if let Some(entry) = self.pictures.remove(&key) {
                bytes -= entry.bytes();
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.pictures.values().map(Entry::bytes).sum()
    }

    pub fn settled(&self) -> bool {
        let waiting = |e: &Entry| matches!(e.picture, Picture::Waiting);
        !self.pictures.values().any(waiting)
    }

    /// Drops everything, because a file was replaced and its picture is out of date.
    pub fn forget(&mut self) {
        let mut queue = lock(&self.queue.0);
        queue.age += 1;
        queue.wanted.clear();
        queue.made.clear();
        self.pictures.clear();
    }

    /// Ask only for what is visible. `space` is the room for the picture in screen pixels.
    pub fn get(&mut self, series: &SeriesRow, space: [u32; 2]) -> View<'_> {
        match &series.representative {
            Some(middle) => self.ask(Key {
                series: series.id,
                middle: (middle.image, middle.source.frame),
                alone: false,
                space,
            }),
            None => View::default(),
        }
    }

    /// The same for one image of a series.
    pub fn image(&mut self, series: SeriesId, image: &FrameEntry, space: [u32; 2]) -> View<'_> {
        self.ask(Key {
            series,
            middle: (image.image, image.source.frame),
            alone: true,
            space,
        })
    }

    fn ask(&mut self, key: Key) -> View<'_> {
        let none = View::default();
        let clock = self.clock;
        let retry = |e: &Entry| matches!(e.picture, Picture::Failed(t) if t.elapsed() > RETRY);
        if self.pictures.get(&key).is_none_or(retry) {
            lock(&self.queue.0).wanted.push(key);
            self.queue.1.notify_one();
            let picture = Picture::Waiting;
            let used = clock;
            self.pictures.insert(key, Entry { picture, used });
        }
        let Some(entry) = self.pictures.get_mut(&key) else {
            return none;
        };
        entry.used = clock;
        match &entry.picture {
            Picture::Ready(texture, note) => View {
                texture: Some(texture),
                failed: false,
                note: note.as_deref(),
            },
            Picture::Waiting => none,
            Picture::Failed(_) => View {
                failed: true,
                ..none
            },
        }
    }
}

impl Entry {
    fn bytes(&self) -> usize {
        match &self.picture {
            Picture::Ready(texture, _) => texture.byte_size(),
            _ => 0,
        }
    }
}

impl Drop for Thumbnails {
    /// The threads would keep the library open.
    fn drop(&mut self) {
        lock(&self.queue.0).closed = true;
        self.queue.1.notify_all();
    }
}

fn make_thumbnails(queue: &(Mutex<Queue>, Condvar), ctx: &egui::Context) {
    loop {
        let (library, key, age) = {
            let mut q = lock(&queue.0);
            loop {
                if q.closed {
                    return;
                }
                if let Some(library) = q.library.clone()
                    && let Some(key) = q.wanted.pop()
                {
                    break (library, key, q.age);
                }
                q = queue.1.wait(q).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let make = AssertUnwindSafe(|| make(&library, &key));
        let picture = catch_unwind(make).unwrap_or(None);
        let mut q = lock(&queue.0);
        if q.age == age {
            // One frame takes over all that is ready by then.
            let first = q.made.is_empty();
            q.made.push((key, picture));
            drop(q);
            if first {
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
    }
}

fn make(library: &Library, key: &Key) -> Option<Made> {
    if key.alone {
        let picture = library.thumbnail(key.middle.0, key.middle.1).ok()?;
        let image = fit(&picture, key.space);
        return Some(Made { image, note: None });
    }
    let found = library
        .series_thumbnail(key.series, &films::thumbnail)
        .ok()?;
    let note = (!found.is_middle).then(|| {
        let frames = library.frame_entries(key.series).unwrap_or_default();
        let shown = |f: &viewer_library::FrameEntry| {
            (f.image, f.source.frame) == (found.image, found.frame)
        };
        match frames.iter().position(shown) {
            Some(i) => format!("Image {} of {}", i + 1, frames.len()),
            None => "Not the middle image".into(),
        }
    });
    let image = fit(&found.picture, key.space);
    Some(Made { image, note })
}

/// Shrinks a picture to the pixels it gets on the screen. Every pixel counts with the area it
/// covers, so thin lines and small digits get paler but have no gaps. A picture that is
/// smaller stays as it is and is enlarged on the screen.
fn fit(picture: &Thumbnail, space: [u32; 2]) -> ColorImage {
    let size = [picture.width as usize, picture.height as usize];
    let to = fitted(size, space);
    if to[0] >= size[0] || to[1] >= size[1] {
        return ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
    }
    let across = weights(size[0], to[0]);
    let down = weights(size[1], to[1]);
    let mut rgba = Vec::with_capacity(to[0] * to[1] * 4);
    for rows in &down {
        for columns in &across {
            let mut sum = [0.0f32; 4];
            for (y, wy) in rows {
                for (x, wx) in columns {
                    let at = (y * size[0] + x) * 4;
                    for (sum, value) in sum.iter_mut().zip(&picture.rgba[at..at + 4]) {
                        *sum += f32::from(*value) * wx * wy;
                    }
                }
            }
            rgba.extend(sum.map(|v| v.round() as u8));
        }
    }
    ColorImage::from_rgba_unmultiplied(to, &rgba)
}

/// The largest size with the same shape that has room.
fn fitted(size: [usize; 2], space: [u32; 2]) -> [usize; 2] {
    let [w, h] = size.map(|v| v.max(1) as f64);
    let scale = (f64::from(space[0]) / w).min(f64::from(space[1]) / h);
    [w, h].map(|v| ((v * scale).round() as usize).max(1))
}

/// For each new pixel the old ones under it, with their share. The shares add up to 1.
fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let step = from as f64 / to as f64;
    let covered = |i: usize| {
        let (start, end) = (i as f64 * step, (i + 1) as f64 * step);
        let last = (end.ceil() as usize).min(from);
        let share = move |p: usize| {
            let part = (end.min(p as f64 + 1.0) - start.max(p as f64)).max(0.0);
            (p, (part / step) as f32)
        };
        (start as usize..last).map(share).collect()
    };
    (0..to).map(covered).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, value: impl Fn(u32, u32) -> u8) -> Thumbnail {
        let at = |i: u32| value(i % width, i / width);
        let rgba = (0..width * height).flat_map(|i| [at(i), at(i), at(i), 255]);
        Thumbnail {
            width,
            height,
            rgba: rgba.collect(),
        }
    }

    #[test]
    fn thin_lines_stay_whole_when_a_picture_is_shrunk() {
        // White lines of one pixel, wherever they are.
        for x in 0..160 {
            let small = fit(
                &picture(160, 160, |c, _| 255 * u8::from(c == x)),
                [116, 108],
            );
            assert_eq!(small.resolution(), [108, 108]);
            let row: u32 = small.pixels()[..108].iter().map(|p| u32::from(p.r())).sum();
            // All of its light is still there: 255 * 108 / 160.
            assert!((171..=173).contains(&row), "{x}: {row}");
        }
        let even = fit(&picture(160, 80, |_, _| 200), [116, 108]);
        assert_eq!(even.resolution(), [116, 58]);
        assert!(even.pixels().iter().all(|p| p.r() == 200 && p.a() == 255));
    }

    #[test]
    fn small_pictures_are_not_changed() {
        let p = picture(64, 32, |x, y| (x + y) as u8);
        assert_eq!(fit(&p, [116, 108]).resolution(), [64, 32]);
        assert_eq!(
            fit(&picture(1, 160, |_, _| 9), [116, 108]).resolution(),
            [1, 160]
        );
        assert_eq!(fitted([160, 160], [232, 216]), [216, 216]);
    }

    #[test]
    fn old_pictures_go_first_and_visible_ones_stay() {
        let ctx = egui::Context::default();
        let mut t = Thumbnails::new(&ctx).unwrap();
        t.clock = 10;
        let key = |n: i64| Key {
            series: SeriesId(n),
            middle: (ImageId(n), 0),
            alone: false,
            space: [10, 10],
        };
        for n in 1..=8 {
            let image = ColorImage::filled([10, 10], egui::Color32::RED);
            let texture = ctx.load_texture("t", image, Default::default());
            let entry = Entry {
                picture: Picture::Ready(texture, None),
                // The last two are visible.
                used: if n > 6 { 10 } else { n as u64 },
            };
            t.pictures.insert(key(n), entry);
        }
        assert_eq!(t.bytes(), 8 * 400);
        t.limit(3200);
        assert_eq!(t.pictures.len(), 8);
        t.limit(2800);
        let left = |t: &Thumbnails| -> Vec<i64> {
            (1..=8)
                .filter(|n| t.pictures.contains_key(&key(*n)))
                .collect()
        };
        assert_eq!(left(&t), vec![4, 5, 6, 7, 8]);
        t.limit(0);
        assert_eq!(left(&t), vec![7, 8]);
        t.forget();
        assert_eq!(t.bytes(), 0);
    }
}
