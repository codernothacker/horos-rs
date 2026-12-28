//! The keys and the buttons of the mouse in the cards are those that the user has now.

use crate::keys;
use crate::viewer::MouseTool;

/// The tools of both buttons of the mouse on an image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Buttons {
    pub left: MouseTool,
    pub right: MouseTool,
}

/// A line that names keys. Without any key it is left out.
#[derive(Clone, Copy, Debug)]
pub struct Hint {
    /// `{}` stands for the keys.
    pub text: &'static str,
    /// Functions of [`keys::actions`].
    pub keys: &'static [&'static str],
}

impl Hint {
    pub fn told(&self) -> Option<String> {
        let named = self.keys.iter().map(|id| keys::of(id));
        let named: Vec<String> = named.filter(|k| !k.is_empty()).collect();
        let (last, others) = named.split_last()?;
        let keys = match others {
            [] => last.clone(),
            _ => format!("{} or {last}", others.join(", ")),
        };
        Some(self.text.replace("{}", &keys))
    }
}

/// How one drags for this. It begins a sentence.
fn drag(tool: MouseTool, buttons: Buttons) -> &'static str {
    match tool {
        _ if buttons.left == tool => "Drag with the left mouse button",
        _ if buttons.right == tool => "Drag with the right mouse button",
        MouseTool::Window => "Hold Alt and drag",
        MouseTool::Move => "Hold Ctrl or Cmd and drag",
        MouseTool::Zoom => "Hold Shift and drag",
        MouseTool::Rotate => "Hold Ctrl or Cmd and Alt, and drag",
        MouseTool::Scroll => "Turn the mouse wheel",
    }
}

/// The names in braces that a text can have.
const DRAGS: [(&str, MouseTool); 3] = [
    ("{Window}", MouseTool::Window),
    ("{Move}", MouseTool::Move),
    ("{Zoom}", MouseTool::Zoom),
];

pub fn fill(text: &str, buttons: Buttons) -> String {
    let mut filled = text.to_owned();
    for (name, tool) in DRAGS {
        if filled.contains(name) {
            filled = filled.replace(name, drag(tool, buttons));
        }
    }
    filled
}
