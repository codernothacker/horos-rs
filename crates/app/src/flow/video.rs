//! Videos: every frame under its own number, the speed, and the message without a decoder.
//! Data: `examples/make_test_data/video.rs`.

use super::base::{CloseStudy, OpenStudy, Pixels};
use super::viewer::{Act, expect};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::viewer::{Content, State, StudyView, Tile};
use eframe::egui;
use std::time::{Duration, Instant};
use viewer_engine::{Command, LoadedFrame};
use viewer_types::Pixels as Values;

pub fn steps() -> Vec<Box<dyn Step>> {
    vec![
        Box::new(OpenStudy {
            place: 0,
            layout: Some((2, 2)),
            name: "videos".into(),
        }),
        Box::new(Act {
            name: "first-frame",
            begin: |stage, app, _| to(stage, app, 0),
            check: |stage, app| {
                frames(stage, app, 0)?;
                faults(stage, app)?;
                missing_decoder(stage, app)
            },
        }),
        Box::new(Pixels),
        Box::new(Act {
            name: "middle-frame",
            begin: |stage, app, _| to(stage, app, 30),
            check: |stage, app| frames(stage, app, 30),
        }),
        // One that the header of the second file does not count.
        Box::new(Act {
            name: "last-frame",
            begin: |stage, app, _| to(stage, app, 59),
            check: |stage, app| frames(stage, app, 59),
        }),
        Box::new(Back { next: 58 }),
        Box::new(Act {
            name: "jump-back",
            begin: |stage, app, _| to(stage, app, 7),
            check: |stage, app| frames(stage, app, 7),
        }),
        Box::new(Play::default()),
        Box::new(CloseStudy { then_all: false }),
    ]
}

fn to(stage: &Stage, app: &mut App, frame: usize) -> Result<(), String> {
    stage.view_mut(app)?.apply_to_all(&Command::GoTo(frame));
    Ok(())
}

fn content<'a>(stage: &Stage, app: &'a App, tile: usize) -> Result<&'a Content, String> {
    let view: &StudyView = stage.view(app).ok_or("no open study")?;
    let content = view.tiles().get(tile).and_then(Tile::content);
    content.ok_or_else(|| "a series is missing".into())
}

/// The number that the frame itself shows: 8 fields in the top fifth, dark or bright.
fn number(frame: &LoadedFrame) -> Option<usize> {
    let Values::Rgba8(rgba) = &frame.frame.pixels else {
        return None;
    };
    let (width, height) = (frame.frame.width as usize, frame.frame.height as usize);
    let bright = |field: usize| {
        let at = height / 10 * width + (2 * field + 1) * width / 16;
        rgba[at * 4 + 1] > 128
    };
    Some((0..8).fold(0, |n, field| n << 1 | usize::from(bright(field))))
}

/// Both H.264 videos have 60 frames and show this one, by what is in it.
fn frames(stage: &Stage, app: &App, wanted: usize) -> Result<(), String> {
    for tile in 0..2 {
        let content = content(stage, app, tile)?;
        if let State::Failed(reason) = content.state() {
            return Err(format!("tile {}: {reason}", tile + 1));
        }
        let (index, frame) = content.shown().ok_or("no frame is shown")?;
        let found = [index, number(frame).ok_or("no colours")?];
        expect("place and number in the picture", &found, &[wanted; 2])?;
        let count = content.viewport.frame_count();
        expect("frames", &[count], &[60])?;
    }
    Ok(())
}

/// What the user is told about the second one, and nothing about the first.
fn faults(stage: &Stage, app: &App) -> Result<(), String> {
    let notes = |tile| -> Result<Vec<String>, String> {
        let content = content(stage, app, tile)?;
        let image = content.key_images.entry(0).ok_or("no images")?.image;
        let film = content.key_images.film(image).ok_or("nothing is known")?;
        Ok(film.notes.clone())
    };
    expect("faults of the first", &notes(0)?, &[])?;
    let said = "The file header says 50 frames, the video has 60.".to_owned();
    expect("faults of the second", &notes(1)?, &[said])
}

/// Plays, or names what to install.
fn missing_decoder(stage: &mut Stage, app: &App) -> Result<(), String> {
    let content = content(stage, app, 2)?;
    match content.state() {
        State::Failed(reason) if reason.contains("Install the MPEG-2 Video Extension") => {
            eprintln!("   no decoder for MPEG-2: {reason}");
            stage.note = Some("MPEG-2 has no decoder here, and the message says so".into());
            Ok(())
        }
        State::Shown => {
            stage.note = Some("MPEG-2 is played, so the message was not seen".into());
            let shown = content.shown().and_then(|s| number(s.1));
            expect("number in the MPEG-2 picture", &[shown], &[Some(0)])
        }
        state => Err(format!("MPEG-2: {state:?}")),
    }
}

/// One frame after the other towards the beginning, which a video cannot do by itself.
struct Back {
    next: usize,
}

impl Step for Back {
    fn name(&self) -> String {
        "scroll-back".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        to(stage, app, self.next)
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        if !stage.settled(app) {
            return Ok(false);
        }
        frames(stage, app, self.next)?;
        if self.next == 30 {
            return Ok(true);
        }
        self.next -= 1;
        to(stage, app, self.next)?;
        Ok(false)
    }
}

/// Plays with the speed of the videos, and looks at what is in the pictures.
#[derive(Default)]
struct Play {
    started: Option<Instant>,
    seen: std::collections::BTreeSet<usize>,
}

impl Step for Play {
    fn name(&self) -> String {
        "play".into()
    }

    fn begin(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<(), String> {
        let view = stage.view_mut(app)?;
        for tile in 0..2 {
            view.activate(tile);
            // As the space bar does, for files without a speed.
            view.toggle_cine(ctx, 10.0);
        }
        self.started = Some(Instant::now());
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        let mut speeds = Vec::new();
        for tile in 0..2 {
            let content = content(stage, app, tile)?;
            let player = content.player.as_ref().filter(|p| p.playing());
            let player = player.ok_or("a video does not play")?;
            let (rate, real) = (player.cine.rate(), player.real_rate().unwrap_or(0.0));
            if (rate - 25.0).abs() > 0.01 {
                return Err(format!("{rate} frames/s instead of 25"));
            }
            speeds.push(format!("{real:.1}"));
            if let Some((index, frame)) = content.shown() {
                expect("number in the picture", &[number(frame)], &[Some(index)])?;
                self.seen.insert(index);
            }
        }
        stage.note = Some(format!(
            "25 frames/s wanted, {} shown, {} different ones seen",
            speeds.join(", "),
            self.seen.len()
        ));
        let elapsed = self.started.ok_or("not started")?.elapsed();
        Ok(elapsed >= Duration::from_secs(5))
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        stage.view_mut(app)?.stop_all();
        match self.seen.len() {
            0..10 => Err(format!("only {} frames were seen", self.seen.len())),
            _ => Ok(()),
        }
    }
}
