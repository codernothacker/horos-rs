//! One series alone, without a study around it: the large preview of the study list.

use super::cine::clock;
use super::key_images::KeyImages;
use super::mouse::Buttons;
use super::tile::{ActiveMark, TileInput};
use super::{Content, Gfx, Settings, Tile};
use eframe::egui::{Rect, Response, Ui};
use std::sync::Arc;
use viewer_engine::{Command, FrameLoader};
use viewer_library::{FrameEntry, SeriesRow};

pub struct Single(Tile);

impl Single {
    /// Begins with the image in the middle, which is also the small picture of the series.
    pub fn new(
        row: SeriesRow,
        entries: Result<Vec<FrameEntry>, String>,
        loader: &FrameLoader,
    ) -> Self {
        Self(match entries {
            Ok(entries) if entries.is_empty() => Tile::Failed(row, "It has no images.".into()),
            Ok(entries) => {
                let middle = entries.len() / 2;
                let mut content = Content::with(row, KeyImages::new(entries, false), loader);
                content.go_to(middle);
                Tile::Open(Box::new(content))
            }
            Err(e) => Tile::Failed(row, e),
        })
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        response: &Response,
        gfx: Option<&Arc<Gfx>>,
        settings: &Settings,
    ) {
        let (buttons, scrolling) = (Buttons::default(), settings.scrolling);
        self.0.input(ui, rect, response, true, buttons, scrolling);
        if let Some(content) = self.0.content_mut() {
            content.take_steps(scrolling.round);
            content.set_smooth(settings.smooth);
            if let Some(next) = content.tick(clock(ui.ctx())) {
                ui.ctx().request_repaint_after(next);
            }
            content.update(ui, gfx);
        }
        let input = TileInput {
            gfx,
            settings,
            active: false,
            mark: ActiveMark::None,
            title: None,
        };
        self.0.draw(ui, rect, response, &input);
    }

    /// The image from 0, and how many there are.
    pub fn place(&self) -> Option<(usize, usize)> {
        let viewport = &self.0.content()?.viewport;
        Some((viewport.state().frame, viewport.frame_count()))
    }

    pub fn go_to(&mut self, image: usize) {
        if let Some(content) = self.0.content_mut() {
            content.apply(Command::GoTo(image));
        }
    }

    pub fn play(&mut self, ui: &Ui, on: bool, rate: f64) {
        match self.0.content_mut() {
            Some(content) if on => content.play(clock(ui.ctx()), rate),
            Some(content) => content.stop(),
            None => {}
        }
    }

    /// It is not on the screen, so it needs no memory.
    pub fn hide(&mut self) {
        if let Some(content) = self.0.content_mut() {
            content.hide();
        }
    }

    pub fn settled(&self) -> bool {
        self.0.settled()
    }
}
