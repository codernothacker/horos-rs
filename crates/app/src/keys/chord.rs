//! Keys that are pressed together.

use eframe::egui::{Key, Modifiers};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    /// Ctrl, and Cmd on a Mac.
    pub command: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: Key,
}

/// The font of the system has no arrows, and these are easier to read.
const NAMES: [(Key, &str); 9] = [
    (Key::ArrowUp, "Up"),
    (Key::ArrowDown, "Down"),
    (Key::ArrowLeft, "Left"),
    (Key::ArrowRight, "Right"),
    (Key::PageUp, "Page up"),
    (Key::PageDown, "Page down"),
    (Key::Plus, "+"),
    (Key::Equals, "="),
    (Key::Minus, "-"),
];

impl Chord {
    pub fn new(modifiers: Modifiers, key: Key) -> Self {
        Self {
            command: modifiers.command || modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            key,
        }
    }

    /// As a file or a text of the program names it. Upper and lower case do not matter.
    pub fn parse(text: &str) -> Option<Self> {
        let mut rest = text.trim();
        let (mut command, mut alt, mut shift) = (false, false, false);
        while let Some((first, more)) = rest.split_once('+') {
            match first.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" => command = true,
                "alt" => alt = true,
                "shift" => shift = true,
                _ => break,
            }
            rest = more.trim();
        }
        let named = NAMES.iter().find(|n| n.1.eq_ignore_ascii_case(rest));
        let key = named.map(|n| n.0).or_else(|| {
            let same = |k: &&Key| k.name().eq_ignore_ascii_case(rest);
            Key::from_name(rest).or_else(|| Key::ALL.iter().find(same).copied())
        })?;
        Some(Self {
            command,
            alt,
            shift,
            key,
        })
    }

    pub fn modifiers(&self) -> Modifiers {
        Modifiers {
            alt: self.alt,
            shift: self.shift,
            command: self.command,
            ..Modifiers::NONE
        }
    }

    /// Of modifiers.
    pub fn count(&self) -> usize {
        [self.command, self.alt, self.shift]
            .into_iter()
            .filter(|on| *on)
            .count()
    }

    /// For a file, the same on every computer.
    pub fn saved(&self) -> String {
        self.text("Ctrl+", self.key.name())
    }

    fn text(&self, command: &str, key: &str) -> String {
        let command = if self.command { command } else { "" };
        let alt = if self.alt { "Alt+" } else { "" };
        let shift = if self.shift { "Shift+" } else { "" };
        format!("{command}{alt}{shift}{key}")
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let command = if cfg!(target_os = "macos") {
            "Cmd+"
        } else {
            "Ctrl+"
        };
        let named = NAMES.iter().find(|n| n.0 == self.key);
        let key = named.map_or(self.key.name(), |n| n.1);
        f.write_str(&self.text(command, key))
    }
}
