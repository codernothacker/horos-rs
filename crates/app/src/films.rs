//! Videos: one set of open ones for all parts of the program.

use std::path::Path;
use std::sync::LazyLock;
use viewer_dicom_core::DicomFile;
use viewer_engine::{AdjustedSource, DicomSource};
use viewer_library::{FrameEntry, NoPicture};
use viewer_types::{Frame, FrameRef};
use viewer_video::{Films, VideoSource};

pub type Source = AdjustedSource<VideoSource<DicomSource>>;

/// The open videos. Each has a decoder, and reading one again takes time.
pub fn films() -> &'static Films {
    static FILMS: LazyLock<Films> = LazyLock::new(|| {
        #[cfg(not(test))]
        return Films::default();
        #[cfg(test)]
        return tests::made_up();
    });
    &FILMS
}

/// Images of all kinds. Every reader has its own, so that none waits for another; only the
/// videos are shared. They come with the pixel sizes and values that were set by hand.
pub fn source() -> Source {
    let files = VideoSource::new(DicomSource::default(), films().clone());
    AdjustedSource::new(files, crate::roi::adjustment)
}

/// For the library, which has no decoder for videos.
pub fn thumbnail(path: &Path, file: &DicomFile, frame: u32) -> Result<Frame, NoPicture> {
    let picture = films().single(path, file, frame, &|| false);
    picture.map_err(|e| match e.is_about_one_frame() {
        true => NoPicture::Frame,
        false => NoPicture::Video,
    })
}

/// Adds the frames that a video has and its file header does not count. `count` gives the real
/// number for the last frame of each file, when it is known. Frames that are missing in the
/// video stay, and say so when they are to be shown.
pub fn with_all_frames(
    entries: Vec<FrameEntry>,
    count: impl Fn(&FrameEntry) -> Option<u32>,
) -> Vec<FrameEntry> {
    let mut all = Vec::with_capacity(entries.len());
    let mut entries = entries.into_iter().peekable();
    while let Some(entry) = entries.next() {
        let is_last = entries.peek().is_none_or(|next| next.image != entry.image);
        let count = is_last.then(|| count(&entry)).flatten().unwrap_or(0);
        let more = entry.source.frame + 1..count;
        let last = entry.clone();
        all.push(entry);
        all.extend(more.map(|frame| FrameEntry {
            source: FrameRef {
                path: last.source.path.clone(),
                frame,
            },
            key_image: false,
            ..last.clone()
        }));
    }
    all
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app::App;
    use crate::print::{Order, What, collect};
    use crate::testing::{
        Program, app, make_test_data, open as open_study, until, view, with_data,
    };
    use crate::viewer::{Content, State, StudyView};
    use egui_kittest::kittest::Queryable;
    use std::time::Duration;
    use viewer_engine::Command;
    use viewer_library::ImageId;
    use viewer_types::Pixels;
    use viewer_video::decoder::{Decoder, Packet, RawPicture};
    use viewer_video::{
        Codec, Container, Film, FilmInfo, Layout, Limits, Matrix, Result, VideoError,
    };

    /// Files of `make_test_data` say in Series Description how the made-up decoder is to
    /// play them: `PLAY <frames> <in a second>` and perhaps a frame that is broken.
    pub fn made_up() -> Films {
        Films::with_opener(|file, limits| {
            let text = file.metadata().series_description.clone();
            let text = text.unwrap_or_default();
            let mut words = text.split(' ');
            if words.next() != Some("PLAY") {
                return Film::open(file, limits);
            }
            let mut number = || words.next()?.parse::<u32>().ok();
            let (count, rate) = (number().unwrap(), number().unwrap());
            let script = Script {
                count,
                step: 10_000_000 / i64::from(rate),
                broken: number(),
                packet: 0,
                next: 0,
            };
            open(script, file.frame_count(), limits)
        })
    }

    fn open(script: Script, declared: u32, limits: Limits) -> Result<Film> {
        let info = FilmInfo {
            codec: Codec::H264,
            container: Container::Mp4,
            width: 16,
            height: 16,
            declared,
            cut_off: false,
        };
        let limits = Limits {
            call: Duration::from_secs(60),
            ..limits
        };
        Ok(Film::new(info, limits, move |_| match script.count {
            0 => Err(VideoError::NoDecoder(Codec::Mpeg2)),
            _ => Ok(script),
        }))
    }

    struct Script {
        count: u32,
        step: i64,
        broken: Option<u32>,
        packet: u32,
        next: u32,
    }

    impl Decoder for Script {
        fn packet(&mut self) -> Result<Option<Packet>> {
            let at = self.packet;
            self.packet += 1;
            Ok((at < self.count).then(|| Packet {
                time: Some(i64::from(at) * self.step),
                key: at.is_multiple_of(4),
            }))
        }

        fn seek(&mut self, time: Option<i64>) -> Result<()> {
            self.next = time.map_or(0, |t| (t / self.step) as u32 / 4 * 4);
            Ok(())
        }

        /// All of it as bright as its number, from 0.
        fn picture(&mut self) -> Result<Option<RawPicture>> {
            let at = self.next;
            self.next += 1;
            let mut data = vec![at as u8; 16 * 16];
            data.extend([128; 16 * 8]);
            Ok((at < self.count).then(|| RawPicture {
                time: i64::from(at) * self.step,
                corrupt: self.broken == Some(at),
                layout: Layout {
                    stride: 16,
                    coded_height: 16,
                    left: 0,
                    top: 0,
                    width: 16,
                    height: 16,
                    matrix: Matrix::Bt601,
                    full_range: true,
                },
                data,
            }))
        }
    }

    fn go(p: &mut Program, tile: usize, frame: usize) {
        let id = view(app(p)).unwrap().id;
        let view = app(p).view_mut(id).unwrap();
        view.activate(tile);
        view.apply(Command::GoTo(frame));
        until(p, "frame", |a| view_of(a).settled());
    }

    fn view_of(a: &App) -> &StudyView {
        view(a).unwrap()
    }

    fn tile(p: &mut Program, tile: usize) -> &Content {
        view_of(app(p)).tiles()[tile].content().unwrap()
    }

    /// How bright the image on the screen is, which is its number.
    fn brightness(p: &mut Program, at: usize) -> u8 {
        let frame = tile(p, at).shown().unwrap().1;
        let Pixels::Rgba8(rgba) = &frame.frame.pixels else {
            panic!("a video is in colour");
        };
        rgba[1]
    }

    #[test]
    fn a_study_with_videos() {
        let folder = tempfile::tempdir().unwrap();
        let mut p = with_data(folder.path(), 1, make_test_data::video::made_up);
        open_study(&mut p, "EX-0131");
        let (id, study) = (view_of(app(&mut p)).id, view_of(app(&mut p)).study);
        app(&mut p).set_layout(id, 2, 2);
        until(&mut p, "videos", |a| {
            let v = view_of(a);
            v.settled() && v.record().len() == 3 && v.record()[0].images == 12
        });

        // The header counts 5 of 12 frames, and 10 in a second instead of 25.
        p.get_by_label_contains("The file header says 5 frames, the video has 12.");
        for frame in [11, 4, 5, 0] {
            go(&mut p, 0, frame);
            assert_eq!(tile(&mut p, 0).shown().unwrap().0, frame);
            assert_eq!(usize::from(brightness(&mut p, 0)), frame);
        }
        let ctx = p.ctx.clone();
        let rate = |p: &mut Program| tile(p, 0).player.as_ref().unwrap().cine.rate();
        app(&mut p).view_mut(id).unwrap().toggle_cine(&ctx, 7.0);
        p.step();
        assert!((rate(&mut p) - 25.0).abs() < 0.01);
        app(&mut p).view_mut(id).unwrap().toggle_cine(&ctx, 7.0);

        // Nothing that is missing is left out: neither the broken frame nor those that the
        // header promises.
        p.get_by_label_contains("The file header says 6 frames, the video has 4.");
        assert_eq!(tile(&mut p, 1).viewport.frame_count(), 6);
        go(&mut p, 1, 3);
        assert_eq!(brightness(&mut p, 1), 3);
        let reason = |p: &mut Program, at| match tile(p, at).state() {
            State::Failed(reason) => reason,
            state => panic!("{state:?}"),
        };
        go(&mut p, 1, 2);
        assert_eq!(reason(&mut p, 1), "frame 3 of the video cannot be decoded");
        go(&mut p, 1, 5);
        assert_eq!(
            reason(&mut p, 1),
            "the video has 4 frames, there is no frame 6"
        );

        assert!(reason(&mut p, 2).contains("Install the MPEG-2 Video Extension"));
        // Faults are no annotation that can be hidden.
        app(&mut p).settings_mut().viewer.annotations = false;
        p.step();
        p.get_by_label_contains("the video has 12.");

        let library = app(&mut p).library().unwrap().clone();
        let series = library.series(study).unwrap();
        let picture = |i: usize| library.series_thumbnail(series[i].id, &thumbnail);
        assert_eq!(picture(0).unwrap().picture.rgba[1], 2);
        // In the middle of 6 is the last of the 4.
        assert_eq!(picture(1).unwrap().picture.rgba[1], 3);
        assert!(picture(2).is_err());

        let order = Order {
            study,
            shown: None,
            what: What::AllSeries,
            every: 1,
            same_part: false,
            shutter: true,
            smooth: true,
            made: None,
        };
        let printed = collect(
            &library,
            &source(),
            &order,
            None,
            &Default::default(),
            &mut |_, _| {},
        );
        let printed = printed.unwrap();
        assert_eq!(printed.pictures.len(), 12 + 6);
        let notes = printed.notes.join(" ");
        for note in [
            "the video has 12.",
            "the video has 4.",
            "A video is left out",
        ] {
            assert!(notes.contains(note), "{notes}");
        }
    }

    #[test]
    fn frames_that_the_header_does_not_count() {
        let entry = |image, frame| FrameEntry {
            image: ImageId(image),
            source: FrameRef {
                path: format!("{image}").into(),
                frame,
            },
            instance_number: None,
            key_image: frame == 0,
        };
        let some = vec![
            entry(1, 0),
            entry(2, 0),
            entry(2, 1),
            entry(3, 0),
            entry(3, 1),
        ];
        let count = |e: &FrameEntry| match e.image.0 {
            2 => Some(4),
            3 => Some(1),
            _ => None,
        };
        let all = with_all_frames(some, count);
        let expected = [(1, 0), (2, 0), (2, 1), (2, 2), (2, 3), (3, 0), (3, 1)];
        assert_eq!(all, expected.map(|(i, f)| entry(i, f)));
        // Once more changes nothing.
        assert_eq!(with_all_frames(all.clone(), count), all);
    }
}
