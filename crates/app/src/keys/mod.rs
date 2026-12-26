//! What the keys do, and which ones the user has given to it.
//!
//! [`actions`] lists every function that has a key or can get one. The settings only hold what
//! differs from the usual keys. Whoever draws a tab takes its keys with [`take`] or
//! [`pressed`]. Texts on buttons and in menus name the usual key; [`told`] puts the one of the
//! user there.

mod actions;
mod chord;
#[cfg(test)]
mod tests;

use actions::AS_IN_HOROS;
pub use actions::{Action, FUNCTIONS, GROUPS, PRESETS, Scope, action, actions, roi_tool};
pub use chord::Chord;

use eframe::egui::{Event, Key, Modifiers, Ui};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

/// The keys of functions that do not have their usual ones, by [`Action::id`]. Functions that
/// this version does not know are kept for the one that wrote them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Settings(BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for Settings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let Value::Object(all) = Value::deserialize(d)? else {
            return Ok(Self::default());
        };
        Ok(Self(all.into_iter().collect()))
    }
}

impl Settings {
    /// None when the function has its usual keys, or when the file makes no sense.
    fn of(&self, action: &Action) -> Option<Vec<Chord>> {
        if action.fixed {
            return None;
        }
        let all = self.0.get(action.id)?.as_array()?;
        let read = |v: &Value| v.as_str().and_then(Chord::parse);
        let good: Vec<Chord> = all.iter().filter_map(read).collect();
        let good: Vec<Chord> = good
            .into_iter()
            .filter(|c| refusal(action, *c).is_none())
            .collect();
        (all.is_empty() || !good.is_empty()).then_some(good)
    }

    /// The keys that a function has now.
    pub fn keys(&self, action: &Action) -> Vec<Chord> {
        self.of(action).unwrap_or_else(|| action.usual.clone())
    }

    pub fn is_changed(&self, action: &Action) -> bool {
        self.of(action).is_some_and(|keys| keys != action.usual)
    }

    pub fn any_changed(&self) -> bool {
        actions().iter().any(|a| self.is_changed(a))
    }

    pub fn set(&mut self, action: &Action, keys: &[Chord]) {
        if keys == action.usual {
            self.0.remove(action.id);
        } else {
            let keys = keys.iter().map(|k| Value::String(k.saved())).collect();
            self.0.insert(action.id.to_owned(), Value::Array(keys));
        }
    }

    /// Another function that would do something as well when these keys are pressed for this one.
    pub fn taken_by(&self, action: &Action, chord: Chord) -> Option<&'static Action> {
        let other = |a: &&Action| {
            a.id != action.id && a.scope.meets(action.scope) && self.keys(a).contains(&chord)
        };
        actions().iter().find(other)
    }

    /// Gives the keys to the function, and takes them from those that have them.
    pub fn give(&mut self, action: &Action, chord: Chord, instead_of: Option<Chord>) {
        while let Some(other) = self.taken_by(action, chord) {
            if other.fixed {
                return;
            }
            let mut keys = self.keys(other);
            keys.retain(|k| *k != chord);
            self.set(other, &keys);
        }
        let mut keys = self.keys(action);
        match instead_of.and_then(|old| keys.iter().position(|k| *k == old)) {
            Some(at) if !keys.contains(&chord) => keys[at] = chord,
            _ if keys.contains(&chord) => {}
            _ => keys.push(chord),
        }
        self.set(action, &keys);
    }

    /// The usual keys, except those that the user has given to something else.
    pub fn as_usual(&mut self, action: &Action) {
        self.0.remove(action.id);
        let free = |c: &Chord| self.taken_by(action, *c).is_none();
        let keys: Vec<Chord> = action.usual.iter().copied().filter(free).collect();
        self.set(action, &keys);
    }

    /// Without what no function of this version has, and what cannot be used.
    pub fn only_known(&mut self) {
        let known = actions().iter().filter_map(|a| Some((a, self.of(a)?)));
        let known: Vec<_> = known.collect();
        self.0.clear();
        for (action, keys) in known {
            self.set(action, &keys);
        }
    }

    /// All of the viewer as in Horos, see [`AS_IN_HOROS`]. Other windows keep their keys.
    pub fn as_in_horos(&mut self) {
        for action in actions().iter().filter(|a| a.scope == Scope::Viewer) {
            self.0.remove(action.id);
        }
        // All at once, as some of them change places.
        for (id, (modifiers, key)) in AS_IN_HOROS {
            if let Some(action) = action(id) {
                self.set(action, &[Chord::new(*modifiers, *key)]);
            }
        }
    }

    pub fn all_as_usual(&mut self) {
        for action in actions() {
            self.0.remove(action.id);
        }
    }
}

/// Why these keys cannot be used for the function.
pub fn refusal(action: &Action, chord: Chord) -> Option<&'static str> {
    let function_key = chord.key.name().len() > 1
        && chord.key.name().starts_with('F')
        && chord.key.name()[1..].parse::<u8>().is_ok();
    match chord.key {
        Key::Escape | Key::Enter | Key::Delete | Key::Backspace | Key::Tab => {
            Some("This key ends, confirms or deletes everywhere, and stays so.")
        }
        Key::C | Key::X | Key::V if chord.command && !chord.shift && !chord.alt => {
            Some("These keys copy, cut and paste.")
        }
        Key::Copy | Key::Cut | Key::Paste => Some("This key copies, cuts or pastes."),
        Key::F4 if chord.alt => Some("Windows closes the window with these keys."),
        _ if action.scope == Scope::Everywhere && !function_key && !chord.command && !chord.alt => {
            Some("This function works in all windows, so it needs Ctrl, Alt or a function key.")
        }
        _ => None,
    }
}

/// The keys of all actions, for quick looks.
struct Keymap {
    /// In the order of [`actions`], and whether the user has chosen them.
    keys: Vec<(Vec<Chord>, bool)>,
    any: bool,
}

impl Keymap {
    fn new(settings: &Settings) -> Self {
        let all = actions().iter();
        let keys: Vec<_> = all
            .map(|a| (settings.keys(a), settings.is_changed(a)))
            .collect();
        let any = keys.iter().any(|k| k.1);
        Self { keys, any }
    }

    /// What the keys do where `scope` is in front. Further modifiers do not matter, as for
    /// typing a plus sign, but the function that names most of them comes first.
    fn resolve(&self, scope: Scope, pressed: Modifiers, key: Key) -> Option<&'static Action> {
        let mut best: Option<((usize, bool), &Action)> = None;
        for (action, (chords, changed)) in actions().iter().zip(&self.keys) {
            if action.scope != scope && action.scope != Scope::Everywhere {
                continue;
            }
            for chord in chords.iter().filter(|c| c.key == key) {
                let rank = (chord.count(), *changed);
                if pressed.matches_logically(chord.modifiers())
                    && best.is_none_or(|(known, _)| rank > known)
                {
                    best = Some((rank, action));
                }
            }
        }
        best.map(|b| b.1)
    }
}

thread_local! {
    /// Of the user. All windows are drawn on one thread.
    static MAP: RefCell<Rc<Keymap>> = RefCell::new(Rc::new(Keymap::new(&Settings::default())));
    /// What is drawn now, for the texts.
    static DRAWN: Cell<Scope> = const { Cell::new(Scope::Everywhere) };
    /// The next keys are for a function that gets them, and do nothing else.
    static CAPTURED: Cell<bool> = const { Cell::new(false) };
}

fn map() -> Rc<Keymap> {
    MAP.with_borrow(Rc::clone)
}

/// From now on.
pub fn use_settings(settings: &Settings) {
    MAP.set(Rc::new(Keymap::new(settings)));
}

pub fn capture(on: bool) {
    CAPTURED.set(on);
}

/// Texts that are made by `draw` are about this scope.
pub fn drawing<R>(scope: Scope, draw: impl FnOnce() -> R) -> R {
    let before = DRAWN.replace(scope);
    let result = draw();
    DRAWN.set(before);
    result
}

/// Takes the keys that belong to `scope`, in the order in which they were pressed.
/// Those of functions that `wanted` does not want are left for others.
pub fn take(ui: &Ui, scope: Scope, wanted: impl Fn(&Action) -> bool) -> Vec<&'static Action> {
    if CAPTURED.get() {
        return Vec::new();
    }
    take_for(ui, scope, scope, wanted)
}

/// Functions that work everywhere, while `front` is in front.
pub fn take_everywhere(
    ui: &Ui,
    front: Scope,
    wanted: impl Fn(&Action) -> bool,
) -> Vec<&'static Action> {
    if CAPTURED.get() {
        return Vec::new();
    }
    take_for(ui, front, Scope::Everywhere, wanted)
}

fn take_for(
    ui: &Ui,
    front: Scope,
    owner: Scope,
    wanted: impl Fn(&Action) -> bool,
) -> Vec<&'static Action> {
    let any = ui.input(|i| {
        let is_key = |e: &Event| matches!(e, Event::Key { pressed: true, .. });
        i.events.iter().any(is_key)
    });
    let mut done = Vec::new();
    if !any {
        return done;
    }
    let map = map();
    ui.input_mut(|i| {
        i.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            let found = map.resolve(front, *modifiers, *key);
            let found = found.filter(|a| a.scope == owner && wanted(a));
            done.extend(found);
            found.is_none()
        });
    });
    done
}

/// How often the function was asked for that usually has this key in `scope`. The keys are
/// consumed. A key that no function has does what it always did.
pub fn pressed(ui: &Ui, scope: Scope, modifiers: Modifiers, key: Key) -> usize {
    if CAPTURED.get() {
        return 0;
    }
    let usual = Chord::new(modifiers, key);
    let known = |a: &&Action| a.scope == scope && !a.fixed && a.usual.contains(&usual);
    match actions().iter().find(known) {
        Some(action) => take_for(ui, scope, scope, |a| a.id == action.id).len(),
        None => ui.input_mut(|i| i.count_and_consume_key(modifiers, key)),
    }
}

/// The function has the keys that it always had.
pub fn is_usual(id: &str) -> bool {
    let at = actions().iter().position(|a| a.id == id);
    at.is_none_or(|i| !map().keys[i].1)
}

/// The first of the keys that a function has now, for a menu. Empty without any.
pub fn of(id: &str) -> String {
    let at = actions().iter().position(|a| a.id == id);
    let map = map();
    let first = at.and_then(|i| map.keys[i].0.first());
    first.map(Chord::to_string).unwrap_or_default()
}

/// All of them.
pub fn all_of(id: &str) -> String {
    let at = actions().iter().position(|a| a.id == id);
    let map = map();
    let all = at.map(|i| map.keys[i].0.iter().map(Chord::to_string));
    all.map(|all| all.collect::<Vec<_>>().join("  "))
        .unwrap_or_default()
}

/// In the fields for the search. Empty when it has no keys any more.
pub fn for_search() -> String {
    match is_usual("search") {
        true => "Ctrl K".into(),
        false => of("search"),
    }
}

/// The keys that a text names, as `F` or `Ctrl+Z`, or those that the user has instead. Empty
/// when there are none any more.
pub fn instead_of(usual: &str) -> Cow<'_, str> {
    let map = map();
    if !map.any {
        return usual.into();
    }
    let chord = match usual {
        "space bar" => Some(Chord::new(Modifiers::NONE, Key::Space)),
        text => Chord::parse(text),
    };
    let Some(chord) = chord else {
        return usual.into();
    };
    let drawn = DRAWN.get();
    let mut both = actions().iter().zip(&map.keys);
    let found = both.find(|(a, _)| {
        (a.scope == drawn || a.scope == Scope::Everywhere) && a.usual.contains(&chord)
    });
    match found {
        Some((_, (now, true))) if now.contains(&chord) => usual.into(),
        Some((_, (now, true))) => {
            let first = now.first().map(Chord::to_string);
            first.unwrap_or_default().into()
        }
        _ => usual.into(),
    }
}

/// A hint that ends with its usual key, as in "Invert (I)", with the key of today.
pub fn told(hint: &str) -> Cow<'_, str> {
    if !map().any {
        return hint.into();
    }
    let Some((text, usual)) = hint.strip_suffix(')').and_then(|t| t.rsplit_once(" (")) else {
        return hint.into();
    };
    match instead_of(usual) {
        now if now == usual => hint.into(),
        now if now.is_empty() => text.into(),
        now => format!("{text} ({now})").into(),
    }
}
