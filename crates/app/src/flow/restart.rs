//! The graphics device is lost twice, and the program shows the same again each time. Data: that
//! of the base part.

use super::base::{Change, OpenStudy, TearOff};
use super::{Picture, Stage, Step};
use crate::app::App;
use crate::session::{OpenWindow, Session};
use eframe::egui;
use viewer_engine::Command;

/// Place of the study with many images in the list, which begins with the latest study.
const AXIAL: u32 = 2;

/// `restarts` says which start of the program this is.
pub fn steps(restarts: usize) -> Vec<Box<dyn Step>> {
    match restarts {
        0 => vec![
            Box::new(OpenStudy {
                place: AXIAL,
                layout: Some((2, 2)),
                name: "first-study".into(),
            }),
            Box::new(Change::new(
                "third-image",
                vec![Command::GoTo(2), Command::ToggleInvert],
            )),
            Box::new(Change::window()),
            Box::new(TearOff(1)),
            Box::new(OpenStudy {
                place: 0,
                layout: None,
                name: "second-study".into(),
            }),
            Box::new(Lose { drawing: false }),
        ],
        1 => vec![
            Box::new(Restored::default()),
            Box::new(Lose { drawing: true }),
        ],
        _ => vec![Box::new(Restored::default())],
    }
}

/// Never done: the program ends.
struct Lose {
    /// In the middle of a frame, and with a panic as in wgpu.
    drawing: bool,
}

impl Step for Lose {
    fn name(&self) -> String {
        "lose-the-device".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(&app.session()).map_err(|e| e.to_string())?;
        std::fs::write(stage.dir.join("session.json"), text).map_err(|e| e.to_string())?;
        if self.drawing {
            stage.lose_while_drawing = true;
        } else {
            app.gpu().ok_or("no device")?.device.destroy();
        }
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, _: &mut App, _: &egui::Context) -> Result<bool, String> {
        Ok(false)
    }
}

#[derive(Default)]
struct Restored {
    /// Whether the user was told about the new start.
    told: Option<bool>,
}

impl Step for Restored {
    fn name(&self) -> String {
        "shown-again".into()
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        _: &egui::Context,
    ) -> Result<bool, String> {
        stage.view = app.first_own_window();
        let ready = app.views_settled() && app.pictures_ready();
        if ready && self.told.is_none() {
            self.told = Some(app.notice.is_some());
            // The images have their size again when the message is read and closed.
            app.close_messages();
            return Ok(false);
        }
        Ok(ready)
    }

    fn check(&mut self, stage: &mut Stage, app: &mut App, _: &[Picture]) -> Result<(), String> {
        let text = std::fs::read(stage.dir.join("session.json")).map_err(|e| e.to_string())?;
        let mut before: Session = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
        let mut now = app.session();
        // Sizes may be rounded to the pixels of the screen.
        let near = |a: OpenWindow, b: OpenWindow| {
            let near = (0..2).all(|i| (a.size[i] - b.size[i]).abs() < 2.0);
            near && a.maximised == b.maximised
        };
        let pairs = before.studies.iter().zip(&now.studies);
        let mut own = pairs.filter_map(|(a, b)| a.own_window.zip(b.own_window));
        if !near(before.window, now.window) || !own.all(|(a, b)| near(a, b)) {
            return Err(format!("sizes differ: {now:?} instead of {before:?}"));
        }
        before.window = now.window;
        for session in [&mut before, &mut now] {
            for study in &mut session.studies {
                study.own_window = study.own_window.map(|_| Default::default());
            }
        }
        if now != before {
            return Err(format!("{now:?} is open instead of {before:?}"));
        }
        // The second loss ends in a panic.
        let log = std::fs::read_to_string(stage.dir.join("flow.txt"));
        let log = log.map_err(|e| e.to_string())?;
        if log.matches(super::HANDED_OVER).count() != 1 {
            return Err("the first loss did not end the program in order".into());
        }
        if self.told != Some(true) {
            return Err("nobody is told about the new start".into());
        }
        Ok(())
    }
}
