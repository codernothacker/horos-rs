//! Typing a name in the list goes to the first patient whose name begins like that.

use super::work::Done;
use super::{Browser, Reveal};
use crate::look::{self, DIM, INK, Weight, widgets};
use eframe::egui::{Event, Key, Modifiers, Rect, Ui, pos2, vec2};
use viewer_library::StudyId;

/// Letters that come later begin a new name, in seconds.
const PAUSE: f64 = 1.0;

#[derive(Default)]
pub struct Jump {
    typed: String,
    /// When the last letter came.
    at: f64,
    /// Counts letters, so that a late answer to fewer of them is recognised.
    ticket: u64,
    due: bool,
    asked: bool,
    nobody: bool,
}

impl Jump {
    /// It is not known yet where the name leads.
    pub fn waits(&self) -> bool {
        self.due || self.asked
    }
}

impl Browser {
    /// Takes the letters that were typed in this frame.
    pub(super) fn letters(&mut self, ui: &Ui) {
        let now = ui.input(|i| i.time);
        let mut fresh = now - self.jump.at <= PAUSE && !self.jump.typed.is_empty();
        let mut typed = String::new();
        ui.input_mut(|i| {
            i.events.retain(|e| match e {
                Event::Text(text) => {
                    typed += text;
                    false
                }
                _ => true,
            });
        });
        // A space selects, unless it is one within a name.
        if !fresh {
            typed = typed.trim_start().to_owned();
        } else if typed.contains(' ') {
            ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space));
        }
        typed.retain(|c| !c.is_control());
        if typed.is_empty() {
            return;
        }
        if !std::mem::replace(&mut fresh, true) {
            self.jump.typed.clear();
        }
        self.jump.typed += &typed;
        self.jump.at = now;
        self.jump.ticket += 1;
        (self.jump.due, self.jump.nobody) = (true, false);
    }

    pub(super) fn go_on_jumping(&mut self) {
        if !self.jump.due || !self.settled() || self.locating {
            return;
        }
        (self.jump.due, self.jump.asked) = (false, true);
        let (query, typed) = (self.whole_query(), self.jump.typed.clone());
        let (generation, ticket) = (self.generation, self.jump.ticket);
        self.long(move |library| Done::Named {
            generation,
            ticket,
            result: library
                .first_named(&query, &typed)
                .map_err(|e| e.to_string()),
        });
    }

    pub(super) fn name_found(
        &mut self,
        generation: u64,
        ticket: u64,
        result: Result<Option<(u32, StudyId)>, String>,
    ) {
        if ticket != self.jump.ticket {
            return;
        }
        self.jump.asked = false;
        if generation != self.generation {
            // The list is another one now.
            self.jump.due = true;
            return;
        }
        match result {
            Ok(Some((index, study))) => {
                self.select(index, study);
                self.scroll_to = Some(Reveal::Study(index));
            }
            Ok(None) => self.jump.nobody = true,
            Err(e) => self.say(format!("The name was not looked for: {e}"), true),
        }
    }

    /// What was typed, over the end of the list, as long as more letters belong to it.
    pub(super) fn jump_note(&self, ui: &Ui, body: Rect) {
        let left = PAUSE - (ui.input(|i| i.time) - self.jump.at);
        if self.jump.typed.is_empty() || left <= 0.0 {
            return;
        }
        ui.request_repaint_after(std::time::Duration::from_secs_f64(left));
        let (text, color) = match self.jump.nobody {
            true => (format!("No name begins with {}", self.jump.typed), DIM),
            false => (self.jump.typed.clone(), INK),
        };
        let room = (body.width() - 40.0).max(0.0);
        let galley = widgets::line(ui, &text, look::BODY, Weight::Semi, color, room);
        let size = galley.size() + vec2(20.0, 10.0);
        let at = pos2(body.left() + 8.0, body.bottom() - size.y - 18.0);
        look::float(ui.painter(), Rect::from_min_size(at, size), 10.0);
        ui.painter().galley(at + vec2(10.0, 5.0), galley, color);
    }

    /// For the tests and `--flow`: the line with the focus.
    pub fn focus_place(&self) -> Option<u32> {
        self.selection.focus().map(|f| f.0)
    }

    /// For the tests and `--flow`: no name begins with what was typed.
    pub fn nobody_named(&self) -> bool {
        self.jump.nobody
    }
}
