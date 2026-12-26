//! Images that arrive while their study is open.

use super::arranged::{is_own, refusal};
use super::marked::row_of;
use super::{Answer, StudyView, Tile};
use crate::tasks::{Bus, Message, Services};
use std::collections::HashSet;
use viewer_library::{Error, FrameEntry, ImageId, Library, SeriesId, SeriesRow, StudyId, StudyRow};

/// The study and the series that are open, after images were added.
pub struct Arrived {
    row: StudyRow,
    series: Vec<SeriesRow>,
    frames: Vec<(SeriesId, Vec<FrameEntry>)>,
}

impl StudyView {
    /// Shows what was added to the study, and changes nothing that the user looks at.
    pub fn follow_arrivals(&mut self, services: Services) {
        // Tiles that show nothing yet have nothing to lose.
        if self.row.is_none() || self.error.is_some() || self.reading.is_some() {
            self.read(services);
            return;
        }
        self.requests += 1;
        self.following = Some(self.requests);
        let open = self.tiles.iter().filter_map(Tile::content);
        // Marked images and parts of series stay as they are: none is to vanish because its
        // mark was removed.
        let open = open.filter(|c| !is_own(c.row.id));
        let open = open.map(|c| (c.row.id, c.key_images.images().collect()));
        let open: Vec<(SeriesId, HashSet<ImageId>)> = open.collect();
        let library = services.library.clone();
        let (view, request, study) = (self.id, self.requests, self.study);
        services.tasks.query(move |bus: &Bus| {
            let result = read(&library, study, &open);
            let result = result.map(Box::new).map_err(|e| e.to_string());
            bus.send(Message::View(view, Answer::Arrived(request, result)));
        });
    }

    pub(super) fn arrived(
        &mut self,
        request: u64,
        result: Result<Box<Arrived>, String>,
        services: Services,
    ) {
        if self.following != Some(request) {
            // Read once more since then.
            return;
        }
        self.following = None;
        let arrived = match result {
            Ok(arrived) => *arrived,
            Err(e) => {
                self.problem = Some(format!("New images are not shown: {e}"));
                return;
            }
        };
        self.rois.set_locked(arrived.row.locked);
        self.rois.look_again();
        self.row = Some(arrived.row);
        self.series = arrived.series;
        for i in 0..self.tiles.len() {
            match &mut self.tiles[i] {
                // The images stay, but the series can have other names or be of somebody else.
                Tile::Open(content) if is_own(content.row.id) => {
                    let id = content.row.id;
                    let Some(row) = row_of(self.study, &self.series, id) else {
                        continue;
                    };
                    match refusal(id, &self.series) {
                        Some(why) => self.tiles[i] = Tile::Failed(row, why),
                        None => content.row = row,
                    }
                }
                Tile::Open(content) => {
                    let id = content.row.id;
                    let shown = content.key_images.entry(content.viewport.state().frame);
                    let shown = shown.map(|e| (e.image, e.source.frame));
                    let has_it = |f: &&(SeriesId, Vec<FrameEntry>)| {
                        f.1.iter().any(|e| Some((e.image, e.source.frame)) == shown)
                    };
                    let own = arrived.frames.iter().find(|f| f.0 == id);
                    // The new images can put the one on screen into another part of its series.
                    let part = own.filter(has_it);
                    let part = part.or_else(|| arrived.frames.iter().find(has_it));
                    let part = part.or(own).filter(|p| !p.1.is_empty());
                    let row = part.and_then(|p| self.series.iter().find(|s| s.id == p.0));
                    if let (Some((_, entries)), Some(row)) = (part, row) {
                        content.renew(row.clone(), entries.clone(), services.loader);
                    } else if !self.series.iter().any(|s| s.id == id) {
                        self.tiles[i] = Tile::Empty;
                    }
                }
                // Its images may have been read before the new ones came.
                Tile::Waiting(old, row) => {
                    let (old, id) = (*old, row.id);
                    self.show_series(i, id, services);
                    if let Tile::Waiting(new, _) = self.tiles[i] {
                        for kept in self.before.iter_mut().filter(|b| b.0 == old) {
                            kept.0 = new;
                        }
                        if let Some(jump) = self.jump.as_mut().filter(|j| j.0 == old) {
                            jump.0 = new;
                        }
                    }
                }
                Tile::Empty | Tile::Failed(..) => {}
            }
        }
        self.renew_overs(services);
        // Empty places are left alone, unless there was nothing to show at all.
        if self.tiles.iter().all(|t| matches!(t, Tile::Empty)) {
            self.fill_tiles(services);
        }
    }
}

/// An image that is not in its series any more is in another one of the study, so then all of
/// them are read.
fn read(
    library: &Library,
    study: StudyId,
    open: &[(SeriesId, HashSet<ImageId>)],
) -> Result<Arrived, Error> {
    let row = library.study(study)?.ok_or(Error::NotFound("study"))?;
    let series = library.series(study)?;
    let mut frames: Vec<(SeriesId, Vec<FrameEntry>)> = Vec::new();
    let mut moved = false;
    for (id, before) in open {
        if series.iter().any(|s| s.id == *id) && !frames.iter().any(|f| f.0 == *id) {
            frames.push((*id, library.frame_entries(*id)?));
        }
        let now = frames.iter().find(|f| f.0 == *id);
        let now: HashSet<_> = now.iter().flat_map(|f| &f.1).map(|e| e.image).collect();
        moved |= !before.is_subset(&now);
    }
    for s in series.iter().filter(|s| moved && s.frame_count > 0) {
        if !frames.iter().any(|f| f.0 == s.id) {
            frames.push((s.id, library.frame_entries(s.id)?));
        }
    }
    Ok(Arrived {
        row,
        series,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::feature::Request;
    use crate::testing::{Program, SLICES, app, make_test_data, shown, start, until, view};
    use eframe::egui::Key;
    use egui_kittest::kittest::Queryable;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn ask(p: &mut Program, request: Request) {
        app(p).with_features(|_, cx| cx.services.ask(request));
        p.step();
    }

    /// Imports the folders, and looks at the open study in every frame until it is all there.
    fn arrive(p: &mut Program, folders: &[PathBuf], images: usize, look: impl Fn(&StudyView)) {
        ask(p, Request::Import(folders.to_vec()));
        let started = Instant::now();
        loop {
            p.step();
            let v = view(app(p)).unwrap();
            look(v);
            let all = v.active().unwrap().key_images.images().count() == images;
            if all && v.settled() && app(p).importing().is_none() {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "not followed");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn an_open_study_shows_what_arrives_later() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path().join("data");
        make_test_data::base::make(&data, SLICES).unwrap();
        let mut p = start(folder.path().join("library"), Vec::new());
        until(&mut p, "library", App::library_open);
        let slices = SLICES as usize;
        let some = [4, 6, 8].map(|i| data.join(format!("ct/{i:04}.dcm")));
        app(&mut p).open_paths(some.to_vec());
        until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
        crate::testing::choose(&mut p, "Windows", "Layout 1 x 2");
        p.step();
        p.get_by_label("Image 1 of 3").click();
        p.key_press(Key::ArrowDown);
        p.step();
        crate::testing::tool(&mut p, "Invert (I)");
        p.step();
        let content = |v: &StudyView| {
            let c = v.active().unwrap();
            let on_screen = c.shown().map(|s| Arc::as_ptr(s.1));
            let mut state = c.viewport.state().clone();
            state.frame = 0;
            (c.source().cloned(), on_screen, state, c.viewport.can_undo())
        };
        shown(&mut p);
        let before = content(view(app(&mut p)).unwrap());
        assert!(before.1.is_some() && before.3);
        assert!(view(app(&mut p)).unwrap().tiles()[1].series().is_none());

        // The rest of the series, some of it before the image on screen, and another series.
        let same = |v: &StudyView| {
            assert_eq!(content(v), before);
            assert!(
                v.tiles()[1].series().is_none(),
                "the empty place stays empty"
            );
            let c = v.active().unwrap();
            // Text on the image belongs to it all the time.
            assert_eq!(c.shown().unwrap().0, c.viewport.state().frame);
        };
        let folders = [data.join("ct"), data.join("ct-coronal")];
        arrive(&mut p, &folders, slices, same);
        assert_eq!(shown(&mut p).0, 6);
        p.get_by_label(&format!("Image 6 of {slices}"));
        assert_eq!(view(app(&mut p)).unwrap().series.len(), 2);
        let id = view(app(&mut p)).unwrap().id;
        app(&mut p).view_mut(id).unwrap().undo(true);
        let state = |p: &mut Program| {
            let v = view(app(p)).unwrap();
            v.active().unwrap().viewport.state().clone()
        };
        assert!(!state(&mut p).invert);
        assert_eq!(state(&mut p).frame, 5);

        // Nothing more: a transfer that brings what is there changes nothing.
        let study = view(app(&mut p)).unwrap().study;
        let now = state(&mut p);
        ask(&mut p, Request::ImagesArrived(study));
        p.step();
        until(&mut p, "read", |a| view(a).unwrap().settled());
        assert_eq!(state(&mut p), now);
    }
}
