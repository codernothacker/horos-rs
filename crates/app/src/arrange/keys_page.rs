//! The tab where functions get other keys.

use super::page::{card, small, whole};
use crate::guide;
use crate::keys::{self, Action, Chord, GROUPS, Settings, refusal};
use crate::pacs::widgets::{Answered, button, field, hint, question, title, warn};
use crate::theme;
use eframe::egui::{self, Event, Key, RichText, Ui, vec2};

/// Pressed for a function that waits for it.
#[derive(Clone, Copy, PartialEq)]
struct Taken {
    chord: Chord,
    by: &'static Action,
}

#[derive(Default)]
pub struct Page {
    search: String,
    /// The function that gets the next keys, and which of its own they replace.
    waits: Option<(&'static Action, Option<Chord>)>,
    taken: Option<Taken>,
    refused: Option<&'static str>,
    /// Keys are only caught while the page is in sight.
    drawn: bool,
    all_usual: bool,
    /// The same for the keys as in Horos.
    horos: bool,
}

impl Page {
    /// Before each frame.
    pub fn logic(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        if !drawn {
            (self.waits, self.taken) = (None, None);
        }
        keys::capture(self.waits.is_some());
    }

    fn end(&mut self) {
        (self.waits, self.taken, self.refused) = (None, None, None);
        keys::capture(false);
    }

    /// Whether something was changed.
    pub fn ui(&mut self, ui: &mut Ui, settings: &mut Settings, has_keys: bool) -> bool {
        self.drawn = true;
        let before = settings.clone();
        if has_keys {
            self.catch(ui, settings);
        }
        whole(ui, |ui| {
            card(ui, |ui| {
                title(ui, "Keyboard Shortcuts");
                hint(
                    ui,
                    "Click a key to press another one for it. A key that is not shown here does \
                     nothing. The same key can do different things in the viewer, in MPR and in \
                     3D.",
                );
                ui.horizontal_wrapped(|ui| {
                    field(
                        ui,
                        "Search in functions and keys",
                        &mut self.search,
                        260.0,
                        "",
                    );
                    ui.vertical(|ui| {
                        ui.add_space(17.0);
                        let any = settings.any_changed();
                        if button(ui, "All as Usual\u{2026}", any).clicked() {
                            self.all_usual = true;
                        }
                        let text = "Keys as in Horos\u{2026}";
                        let change = button(ui, text, true);
                        guide::seen(ui, guide::chapters::KEYS, "horos", change.rect);
                        if change.clicked() {
                            self.horos = true;
                        }
                    });
                });
                if self.all_usual {
                    let text = "Give every function its usual keys again?";
                    match question(ui, text, "Usual Keys") {
                        Answered::NotYet => {}
                        Answered::No => self.all_usual = false,
                        Answered::Yes => {
                            settings.all_as_usual();
                            self.all_usual = false;
                            self.end();
                        }
                    }
                }
            });
            if self.horos {
                card(ui, |ui| {
                    let text = "Give the viewer the keys that Horos has? W, M, Z and I choose \
                                what the mouse does, and Reset, Invert and others get theirs \
                                together with Shift. The keys that you chose for the viewer are \
                                replaced.";
                    match question(ui, text, "Keys as in Horos") {
                        Answered::NotYet => {}
                        Answered::No => self.horos = false,
                        Answered::Yes => {
                            settings.as_in_horos();
                            self.horos = false;
                            self.end();
                        }
                    }
                });
            }
            for group in GROUPS {
                let search = self.search.trim().to_lowercase();
                let fits = |a: &&'static Action| {
                    let of_it = settings.keys(a);
                    a.group == group
                        && (search.is_empty()
                            || a.name.to_lowercase().contains(&search)
                            || group.to_lowercase().contains(&search)
                            || of_it.iter().any(|k| k.to_string().to_lowercase() == search))
                };
                let some: Vec<&'static Action> = keys::actions().iter().filter(fits).collect();
                if some.is_empty() {
                    continue;
                }
                card(ui, |ui| {
                    title(ui, group);
                    for action in some {
                        ui.push_id(action.id, |ui| self.line(ui, action, settings));
                    }
                });
            }
        });
        *settings != before
    }

    fn line(&mut self, ui: &mut Ui, action: &'static Action, settings: &mut Settings) {
        let waits = self.waits.filter(|w| w.0.id == action.id);
        ui.horizontal_wrapped(|ui| {
            let wide = (ui.available_width() * 0.5).clamp(200.0, 420.0);
            let color = if action.fixed {
                theme::DIM
            } else {
                theme::TEXT
            };
            let text = egui::Label::new(RichText::new(action.name).color(color)).truncate();
            ui.allocate_ui(vec2(wide, theme::CONTROL), |ui| {
                ui.set_min_width(wide);
                ui.add(text);
            });
            let known = settings.keys(action);
            if action.fixed {
                let all: Vec<String> = known.iter().map(Chord::to_string).collect();
                ui.label(RichText::new(all.join("  ")).color(theme::DIM))
                    .on_hover_text("These keys are always the same");
                return;
            }
            for chord in known {
                if waits.is_some_and(|w| w.1 == Some(chord)) {
                    ui.label(RichText::new("Press the new keys").color(theme::ACCENT));
                    if small(
                        ui,
                        "Remove",
                        &format!("Remove {chord} from {}", action.name),
                        true,
                    ) {
                        let mut keys = settings.keys(action);
                        keys.retain(|k| *k != chord);
                        settings.set(action, &keys);
                        self.end();
                    }
                } else {
                    let name = format!("{}, {}: {chord}", action.group, action.name);
                    if small(ui, &chord.to_string(), &name, true) {
                        self.wait(action, Some(chord));
                    }
                }
            }
            match waits {
                Some((_, None)) => {
                    ui.label(RichText::new("Press the keys").color(theme::ACCENT));
                }
                _ => {
                    if small(
                        ui,
                        "+",
                        &format!("Add a key for {}, {}", action.group, action.name),
                        true,
                    ) {
                        self.wait(action, None);
                    }
                }
            }
            if waits.is_some() && small(ui, "Cancel", "Leave the keys as they are", true) {
                self.end();
            }
            let name = format!("Usual keys for {}, {}", action.group, action.name);
            if settings.is_changed(action) && small(ui, "As usual", &name, true) {
                settings.as_usual(action);
                self.end();
            }
        });
        let Some((_, instead_of)) = waits else {
            return;
        };
        if let Some(why) = self.refused {
            warn(ui, why);
        }
        if let Some(Taken { chord, by }) = self.taken {
            if by.fixed {
                warn(
                    ui,
                    &format!("{chord} is always for \u{201c}{}\u{201d}.", by.name),
                );
                return;
            }
            let text = format!(
                "{chord} is for \u{201c}{}\u{201d} ({}) now. Take it from there?",
                by.name, by.group
            );
            match question(ui, &text, "Take It") {
                Answered::NotYet => {}
                Answered::No => self.end(),
                Answered::Yes => {
                    settings.give(action, chord, instead_of);
                    self.end();
                }
            }
        }
    }

    fn wait(&mut self, action: &'static Action, instead_of: Option<Chord>) {
        self.end();
        self.waits = Some((action, instead_of));
        keys::capture(true);
    }

    /// Takes the next keys for the function that waits.
    fn catch(&mut self, ui: &Ui, settings: &mut Settings) {
        let Some((action, instead_of)) = self.waits else {
            return;
        };
        let pressed = ui.input_mut(|i| {
            let at = i.events.iter().position(|e| {
                matches!(
                    e,
                    Event::Key { pressed: true, .. } | Event::Copy | Event::Cut
                ) || matches!(e, Event::Paste(_))
            })?;
            let event = i.events.remove(at);
            // Nothing is typed anywhere with it.
            i.events
                .retain(|e| !matches!(e, Event::Text(_) | Event::Key { .. }));
            Some(event)
        });
        let (key, modifiers) = match pressed {
            Some(Event::Key { key, modifiers, .. }) => (key, modifiers),
            Some(_) => (Key::Copy, egui::Modifiers::NONE),
            None => return,
        };
        if key == Key::Escape {
            return self.end();
        }
        let chord = Chord::new(modifiers, key);
        self.taken = None;
        self.refused = refusal(action, chord);
        if self.refused.is_some() {
            return;
        }
        match settings.taken_by(action, chord) {
            Some(by) => self.taken = Some(Taken { chord, by }),
            None => {
                settings.give(action, chord, instead_of);
                self.end();
            }
        }
    }
}
