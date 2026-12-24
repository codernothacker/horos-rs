//! What the keys do.

use super::{StudyView, ViewContext, ViewRequest};
use eframe::egui::{Key, Modifiers, Ui};
use viewer_engine::{Command, Zoom};

impl StudyView {
    pub(super) fn keys(&mut self, ui: &Ui, cx: &mut ViewContext) {
        let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::F11) {
            cx.requests.push(ViewRequest::FullScreen(!cx.full_screen));
        }
        if pressed(Key::K) {
            self.toggle_key(cx.services);
        }
        for (key, forward) in [(Key::N, true), (Key::P, false)] {
            if pressed(key) {
                self.step_to_key(forward);
            }
        }
        // One step back: to all tiles, then to the usual window.
        if (self.enlarged.is_some() || cx.full_screen) && pressed(Key::Escape) {
            if self.enlarged.is_some() {
                self.toggle_enlarged();
            } else {
                cx.requests.push(ViewRequest::FullScreen(false));
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space)) {
            self.toggle_cine(ui.ctx(), cx.settings.cine_rate);
        }
        let commands = [
            (Key::ArrowUp, Command::Scroll(-1)),
            (Key::ArrowLeft, Command::Scroll(-1)),
            (Key::ArrowDown, Command::Scroll(1)),
            (Key::ArrowRight, Command::Scroll(1)),
            (Key::PageUp, Command::Scroll(-10)),
            (Key::PageDown, Command::Scroll(10)),
            (Key::Home, Command::GoTo(0)),
            (Key::End, Command::GoTo(usize::MAX)),
            (Key::I, Command::ToggleInvert),
            (Key::H, Command::FlipHorizontal),
            (Key::V, Command::FlipVertical),
            (Key::F, Command::SetZoom(Zoom::Fit)),
            (Key::R, Command::Reset),
        ];
        for (key, command) in commands {
            let times = ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key));
            for _ in 0..times {
                self.apply(command.clone());
            }
        }
        let Some(content) = self.active_mut() else {
            return;
        };
        let redo = Modifiers::COMMAND | Modifiers::SHIFT;
        if ui
            .input_mut(|i| i.consume_key(redo, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y))
        {
            content.redo();
        } else if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            content.undo();
        }
    }
}
