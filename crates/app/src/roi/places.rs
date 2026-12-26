//! Where the values of ROIs are written: beside each of them, never over the texts of the
//! image, and with a bounded amount of work, however many there are.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};
use std::collections::HashMap;
use viewer_roi_tools::{ImageKey, RoiId};

/// With more ROIs than this on one image, only the values of selected ones are shown, and of
/// the one under the pointer.
pub const MANY: usize = 200;
/// No more values than this then. More would cover the image and each other.
pub const CHOSEN: usize = 20;
/// The same for all images on the screen together.
pub const IN_A_FRAME: usize = 2 * MANY;
/// Boxes that are compared in one frame, after which no other search of the whole image begins.
/// The labels that wait get a place beside their ROI, and have their turn in the next frames.
const COMPARED: usize = 300_000;
/// Places on the whole image, not more than about.
const SEARCHED: f32 = 3000.0;
/// Up to so many labels are also kept apart from each other by a search. More of them would
/// cover the image.
const APART: usize = 20;

/// What the user reads when values are left out.
pub fn left_out(rois: usize) -> String {
    format!("{rois} ROIs: only values of selected ones (up to {CHOSEN}) or under the pointer")
}

/// A box with values that needs a place.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub id: Option<RoiId>,
    /// The ROI on the screen.
    pub of: Rect,
    pub size: Vec2,
    pub gap: f32,
    /// Where the user has put it, from [`Self::base`].
    pub moved: Option<Vec2>,
}

impl Wanted {
    /// Where it would be if it was in nobody's way.
    pub fn base(&self) -> Pos2 {
        self.of.right_bottom() + vec2(self.gap, 4.0)
    }

    fn beside(&self) -> [Pos2; 7] {
        let (of, size, gap) = (self.of, self.size, self.gap);
        [
            self.base(),
            pos2(of.right() + gap, of.top()),
            pos2(of.left(), of.bottom() + gap),
            pos2(of.left(), of.top() - size.y - gap),
            pos2(of.left() - size.x - gap, of.top()),
            pos2(of.left() - size.x - gap, of.bottom() + 4.0),
            pos2(of.right() + gap, of.top() - size.y - 4.0),
        ]
    }
}

/// All that the places on one image follow from.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub room: Rect,
    /// Written on the image, and never covered.
    pub texts: Vec<Rect>,
    /// ROIs. It is better not to cover them.
    pub boxes: Vec<Rect>,
    pub wanted: Vec<Wanted>,
}

struct Kept {
    scene: Scene,
    places: Vec<Rect>,
    /// They cover a text, and the image was not searched for them yet.
    open: Vec<usize>,
}

/// The places are kept for as long as nothing moves.
#[derive(Default)]
pub struct Places {
    /// By tile and image.
    kept: HashMap<(usize, ImageKey), Kept>,
    used: Vec<(usize, ImageKey)>,
    /// Boxes that were compared in this frame, in searches of the whole image.
    searched: usize,
    /// And all of them, also of other frames.
    #[cfg(test)]
    pub work: usize,
}

/// The area that two have in common. Quick when it is nothing, as nearly always.
fn covered(a: Rect, b: Rect) -> f32 {
    let width = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
    let height = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
    if width > 0.0 && height > 0.0 {
        width * height
    } else {
        0.0
    }
}

impl Places {
    /// After a frame: what was not shown is forgotten. True when there is more to do.
    pub fn end_frame(&mut self) -> bool {
        let used = std::mem::take(&mut self.used);
        self.kept.retain(|key, _| used.contains(key));
        self.searched = 0;
        self.is_open()
    }

    pub fn is_open(&self) -> bool {
        self.kept.values().any(|k| !k.open.is_empty())
    }

    /// One for each that is wanted.
    pub fn of(&mut self, tile: usize, image: ImageKey, scene: Scene) -> Vec<Rect> {
        let key = (tile, image);
        self.used.push(key);
        let before = self.kept.remove(&key);
        let kept = match before {
            Some(kept) if kept.scene == scene => self.go_on(kept),
            before => self.begin(scene, before),
        };
        let places = kept.places.clone();
        self.kept.insert(key, kept);
        places
    }

    fn begin(&mut self, scene: Scene, before: Option<Kept>) -> Kept {
        // In the middle of a movement, a label that was searched for stays where it is beside
        // its ROI.
        let before: HashMap<RoiId, Vec2> = before
            .iter()
            .flat_map(|k| k.scene.wanted.iter().zip(&k.places))
            .filter_map(|(w, at)| Some((w.id?, at.min - w.base())))
            .collect();
        let mut places: Vec<Rect> = Vec::with_capacity(scene.wanted.len());
        let mut open = Vec::new();
        for (i, wanted) in scene.wanted.iter().enumerate() {
            let at = if let Some(moved) = wanted.moved {
                scene.inside(wanted, wanted.base() + moved)
            } else {
                let all = wanted.beside().into_iter();
                let near = self.best(&scene, wanted, &places, all, false);
                let is_free = |at: Rect| {
                    !scene.covers_text(at)
                        && (scene.wanted.len() > APART
                            || places.iter().all(|other| covered(at, *other) == 0.0))
                };
                if is_free(near) {
                    near
                } else if self.searched < COMPARED {
                    self.search(&scene, wanted, &places)
                } else {
                    open.push(i);
                    let old = wanted.id.and_then(|id| before.get(&id));
                    let old = old.map(|by| scene.inside(wanted, wanted.base() + *by));
                    old.filter(|at| is_free(*at)).unwrap_or(near)
                }
            };
            places.push(at);
        }
        Kept {
            scene,
            places,
            open,
        }
    }

    fn go_on(&mut self, mut kept: Kept) -> Kept {
        while self.searched < COMPARED && !kept.open.is_empty() {
            let i = kept.open.remove(0);
            // Not in its own way.
            kept.places[i] = Rect::NOTHING;
            kept.places[i] = self.search(&kept.scene, &kept.scene.wanted[i], &kept.places);
        }
        kept
    }

    /// Anywhere on the image, but not far.
    fn search(&mut self, scene: &Scene, wanted: &Wanted, labels: &[Rect]) -> Rect {
        let (room, size) = (scene.room, wanted.size);
        let step = (room.width() * room.height() / SEARCHED).sqrt().max(16.0);
        let steps = |from: f32, to: f32| {
            (0..=((to - from) / step).max(0.0) as u16).map(move |i| from + f32::from(i) * step)
        };
        let all = steps(room.top(), room.bottom() - size.y)
            .flat_map(|y| steps(room.left(), room.right() - size.x).map(move |x| pos2(x, y)));
        self.best(scene, wanted, labels, all, true)
    }

    /// The first of the best. Text over text cannot be read, text over an ROI only hides it.
    fn best(
        &mut self,
        scene: &Scene,
        wanted: &Wanted,
        labels: &[Rect],
        all: impl Iterator<Item = Pos2>,
        far: bool,
    ) -> Rect {
        const NEVER: f32 = 1e9;
        let mut work = 0;
        let mut best = (scene.inside(wanted, wanted.base()), f32::INFINITY);
        for at in all {
            let at = scene.inside(wanted, at);
            let mut cost = if far {
                at.center().distance(wanted.of.center())
            } else {
                0.0
            };
            for text in &scene.texts {
                work += 1;
                if covered(at, *text) > 0.0 {
                    cost += NEVER;
                }
            }
            for (others, weight) in [(labels, 100.0), (&scene.boxes[..], 1.0)] {
                for other in others {
                    // It cannot become the best any more.
                    if cost >= best.1 {
                        break;
                    }
                    work += 1;
                    cost += covered(at, *other) * weight;
                }
            }
            if cost < best.1 {
                best = (at, cost);
            }
        }
        #[cfg(test)]
        {
            self.work += work;
        }
        if far {
            self.searched += work;
        }
        best.0
    }
}

impl Scene {
    fn inside(&self, wanted: &Wanted, at: Pos2) -> Rect {
        let (room, size) = (self.room, wanted.size);
        let x = at.x.min(room.right() - size.x).max(room.left());
        let y = at.y.min(room.bottom() - size.y).max(room.top());
        Rect::from_min_size(pos2(x, y), size)
    }

    fn covers_text(&self, at: Rect) -> bool {
        self.texts.iter().any(|t| covered(at, *t) > 0.0)
    }
}

/// The nearest place to `wanted` in `room` where nothing else is, above or below it or at the
/// sides of the room. `wanted` when there is none.
pub fn beside(wanted: Rect, room: Rect, taken: &[Rect]) -> Rect {
    let is_free = |at: &Rect| !taken.iter().any(|t| t.expand(4.0).intersects(*at));
    let columns = [
        wanted.left(),
        room.center().x - wanted.width() / 2.0,
        room.left(),
        room.right() - wanted.width(),
    ];
    // The edges of what is there are where a free place begins.
    let rows = taken
        .iter()
        .flat_map(|t| [t.top() - 5.0 - wanted.height(), t.bottom() + 5.0]);
    let rows: Vec<f32> = rows.chain([wanted.top()]).collect();
    let all = columns
        .iter()
        .flat_map(|x| rows.iter().map(move |y| pos2(*x, *y)));
    let all = all.map(|min| Rect::from_min_size(min, wanted.size()));
    let away = |at: &Rect| (at.min - wanted.min).length();
    all.filter(|at| room.contains_rect(*at) && is_free(at))
        .min_by(|a, b| away(a).total_cmp(&away(b)))
        .unwrap_or(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1600.0, 1000.0));

    fn wanted(of: Rect) -> Wanted {
        Wanted {
            id: None,
            of,
            size: vec2(150.0, 60.0),
            gap: 6.0,
            moved: None,
        }
    }

    fn square(x: f32, y: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), Vec2::splat(20.0))
    }

    /// All labels on one spot, beside texts in its corners.
    fn scene(labels: usize, of: Rect, texts: Vec<Rect>) -> Scene {
        Scene {
            room: ROOM,
            texts,
            boxes: vec![of; labels],
            wanted: vec![wanted(of); labels],
        }
    }

    /// The whole image but one corner is covered by texts.
    fn full() -> Vec<Rect> {
        let left = Rect::from_min_max(ROOM.min, pos2(1300.0, 1000.0));
        vec![left, Rect::from_min_max(ROOM.min, pos2(1600.0, 700.0))]
    }

    #[test]
    fn labels_do_not_cover_each_other_or_a_text() {
        let mut places = Places::default();
        let of = square(800.0, 500.0);
        let all = places.of(0, ImageKey(0), scene(3, of, vec![]));
        // To the right and below, then two others beside it.
        assert_eq!(all[0].min, pos2(826.0, 524.0));
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| covered(*a, *b) == 0.0));
            assert_eq!(covered(*a, of), 0.0);
        }
        // The places beside it are all taken by text.
        places.end_frame();
        let all = places.of(0, ImageKey(0), scene(1, of, full()));
        assert!(all[0].left() >= 1300.0 && all[0].top() >= 700.0, "{all:?}");
    }

    #[test]
    fn a_few_do_not_cover_each_other() {
        // Seven ROIs on one spot of a narrow image: there are not seven places beside them.
        let mut places = Places::default();
        let mut crowd = scene(7, square(300.0, 400.0), vec![]);
        crowd.room = Rect::from_min_max(pos2(0.0, 0.0), pos2(560.0, 900.0));
        for wanted in &mut crowd.wanted {
            wanted.size = vec2(180.0, 90.0);
        }
        let mut all = places.of(0, ImageKey(0), crowd.clone());
        while places.end_frame() {
            all = places.of(0, ImageKey(0), crowd.clone());
        }
        for (i, a) in all.iter().enumerate() {
            assert!(crowd.room.contains_rect(*a), "{a:?}");
            for b in &all[..i] {
                assert_eq!(covered(*a, *b), 0.0, "{all:?}");
            }
        }
    }

    #[test]
    fn the_work_of_a_frame_is_bounded() {
        let mut places = Places::default();
        let of = square(300.0, 300.0);
        // As many as there can be: each is compared at 7 places with all before it and all
        // ROIs. On one spot this never leads to a search of the whole image.
        let crowd = scene(MANY, of, vec![]);
        places.of(0, ImageKey(0), crowd.clone());
        assert!(places.work <= 7 * MANY * 2 * MANY, "{}", places.work);
        assert!(!places.end_frame());
        // The next frames do nothing.
        places.work = 0;
        places.of(0, ImageKey(0), crowd);
        assert_eq!(places.work, 0);
        places.end_frame();

        // Every one of them needs the search. It is for few in one frame.
        let crowd = scene(MANY, of, full());
        let one_search = SEARCHED as usize * 11 / 10 * (2 * MANY + 2);
        let mut frames = 0;
        loop {
            places.work = 0;
            let all = places.of(0, ImageKey(0), crowd.clone());
            let beside = 7 * MANY * (2 * MANY + 2);
            assert!(places.work <= beside + COMPARED + one_search);
            frames += 1;
            if !places.end_frame() {
                assert!(all.iter().all(|at| !crowd.covers_text(*at)));
                break;
            }
        }
        assert!((2..=MANY).contains(&frames), "{frames}");
        places.work = 0;
        places.of(0, ImageKey(0), crowd);
        assert_eq!(places.work, 0);
    }

    #[test]
    fn labels_keep_their_places_beside_rois_that_move() {
        let mut document = viewer_roi_tools::Document::default();
        let roi = viewer_roi::Roi::new(viewer_roi::Shape::Point(viewer_roi::Point::new(0.0, 0.0)));
        let ids = document.load(ImageKey(0), vec![roi; MANY]);
        let mut places = Places::default();
        let at = |y: f32| {
            let mut scene = scene(MANY, square(1300.0, y), full());
            for (wanted, id) in scene.wanted.iter_mut().zip(&ids) {
                wanted.id = Some(*id);
            }
            scene
        };
        let mut before = places.of(0, ImageKey(0), at(850.0));
        while places.end_frame() {
            before = places.of(0, ImageKey(0), at(850.0));
        }
        let after = places.of(0, ImageKey(0), at(845.0));
        // The last one has no turn in this frame, and moves along if there is room.
        let (a, b) = (before.last().unwrap(), after.last().unwrap());
        let along = a.translate(vec2(0.0, -5.0));
        assert!(!at(845.0).covers_text(*b));
        assert!(*b == along || along.top() < 700.0, "{a:?} {b:?}");
    }

    #[test]
    fn a_note_is_where_nothing_else_is() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
        let room = rect(0.0, 0.0, 400.0, 300.0);
        let wanted = rect(100.0, 100.0, 200.0, 20.0);
        assert_eq!(beside(wanted, room, &[]), wanted);
        // It goes above the card, whose lower end is further away.
        let card = rect(150.0, 90.0, 100.0, 80.0);
        assert_eq!(
            beside(wanted, room, &[card]),
            rect(100.0, 65.0, 200.0, 20.0)
        );
        // Another card is there, so below.
        let above = rect(0.0, 0.0, 400.0, 80.0);
        let below = beside(wanted, room, &[card, above]);
        assert_eq!(below, rect(100.0, 175.0, 200.0, 20.0));
        assert_eq!(beside(wanted, room, &[room]), wanted);
    }
}
