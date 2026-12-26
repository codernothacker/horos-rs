//! What a drag with each mouse button does to an image.

use super::tile::Content;
use eframe::egui::{CursorIcon, Modifiers, PointerButton, Pos2, Rect, Response, Ui, Vec2};
use serde::{Deserialize, Serialize};
use viewer_engine::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseTool {
    Window,
    Move,
    Zoom,
    Rotate,
    Scroll,
}

impl MouseTool {
    pub const ALL: [Self; 5] = [
        Self::Window,
        Self::Move,
        Self::Zoom,
        Self::Rotate,
        Self::Scroll,
    ];

    pub fn hint(self) -> &'static str {
        match self {
            Self::Window => "Window level and width (Alt + drag)",
            Self::Move => "Move (Ctrl + drag, or the middle button)",
            Self::Zoom => "Zoom (Shift + drag)",
            Self::Rotate => "Rotate (Ctrl + Alt + drag)",
            Self::Scroll => "Scroll through the images",
        }
    }

    fn cursor(self) -> CursorIcon {
        match self {
            Self::Window => CursorIcon::Default,
            Self::Move => CursorIcon::Grabbing,
            Self::Zoom => CursorIcon::ZoomIn,
            Self::Rotate => CursorIcon::Alias,
            Self::Scroll => CursorIcon::AllScroll,
        }
    }
}

/// The tool of each button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Buttons {
    pub left: MouseTool,
    pub right: MouseTool,
}

impl Default for Buttons {
    fn default() -> Self {
        Self {
            left: MouseTool::Window,
            right: MouseTool::Zoom,
        }
    }
}

impl Buttons {
    /// Keys that are held choose another tool, whatever the button is.
    fn tool(self, button: PointerButton, keys: Modifiers) -> MouseTool {
        let control = keys.command || keys.ctrl;
        match button {
            _ if control && keys.alt => MouseTool::Rotate,
            _ if keys.shift => MouseTool::Zoom,
            _ if control => MouseTool::Move,
            _ if keys.alt => MouseTool::Window,
            PointerButton::Primary => self.left,
            PointerButton::Secondary => self.right,
            _ => MouseTool::Move,
        }
    }
}

/// What the wheel does, and a drag that zooms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scrolling {
    /// Turning the wheel towards the user goes back.
    pub reversed: bool,
    /// The wheel goes over more images when it is turned fast.
    pub faster: bool,
    /// After the last image comes the first one again.
    pub round: bool,
    /// After the last image comes the next series.
    pub next_series: bool,
    /// The same for radiographs, mammograms and the like only.
    pub next_projection: bool,
    /// Zoom about the place under the pointer, or about the middle of the image.
    pub at_pointer: bool,
}

impl Default for Scrolling {
    fn default() -> Self {
        Self {
            reversed: false,
            faster: false,
            round: false,
            next_series: false,
            next_projection: true,
            at_pointer: true,
        }
    }
}

/// How fast the wheel turns, for [`Scrolling::faster`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Turning {
    /// Notches in a second, with the direction.
    speed: f32,
    at: Option<f64>,
}

impl Turning {
    /// Up to this speed one notch is one image.
    const SLOW: f32 = 10.0;
    /// From one turn to the next in seconds. After more it begins again.
    const PAUSE: f64 = 0.2;
    const MOST: f32 = 6.0;

    /// Images for these notches, which came in one frame at a time in seconds.
    pub fn images(&mut self, notches: f32, now: f64) -> f32 {
        let gap = self.at.replace(now).map(|at| now - at);
        let gap = gap.filter(|g| *g < Self::PAUSE && self.speed * notches >= 0.0);
        // The first turn says nothing about the speed.
        self.speed = gap.map_or(0.0, |gap| {
            (self.speed + notches / gap.max(0.001) as f32) / 2.0
        });
        notches
            * (self.speed.abs() / Self::SLOW)
                .clamp(1.0, Self::MOST)
                .floor()
    }
}

/// A drag that goes on. The keys count at its start only.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    button: PointerButton,
    tool: MouseTool,
    from: Pos2,
    /// Images that were not a whole step yet.
    steps: f32,
}

/// Pointer movement in points that makes an image about 2.7 times larger.
const ZOOM: f32 = 150.0;

/// How far a point went around the middle, clockwise.
fn turned(middle: Pos2, before: Pos2, now: Pos2) -> f64 {
    let (a, b) = (before - middle, now - middle);
    // Beside the middle a small step is a wild turn.
    if a.length() < 8.0 || b.length() < 8.0 {
        return 0.0;
    }
    let cross = a.x * b.y - a.y * b.x;
    f64::from(cross.atan2(a.dot(b)))
}

impl Content {
    /// The window of the series on top, if that is the one to be changed.
    fn window_over(&mut self, by: Vec2) -> bool {
        let over = self.over.as_mut().filter(|o| o.own_window);
        let Some(look) = over.and_then(|o| o.look.as_mut()) else {
            return false;
        };
        look.drag(by.x.into(), by.y.into());
        true
    }

    /// `cell` is the place of the image under the pointer. The main button can belong to the
    /// ROI tools.
    pub(super) fn drag(
        &mut self,
        ui: &Ui,
        cell: Rect,
        response: &Response,
        main_button: bool,
        buttons: Buttons,
        scrolling: Scrolling,
    ) {
        if response.drag_started() {
            let pressed = [
                PointerButton::Primary,
                PointerButton::Secondary,
                PointerButton::Middle,
            ];
            let button = pressed.into_iter().find(|b| response.dragged_by(*b));
            let button = button.filter(|b| main_button || *b != PointerButton::Primary);
            let from = response.interact_pointer_pos();
            self.dragging = button.zip(from).map(|(button, from)| Drag {
                button,
                tool: buttons.tool(button, ui.input(|i| i.modifiers)),
                from: from - response.drag_delta(),
                steps: 0.0,
            });
            if self.dragging.is_some() {
                self.viewport.begin_gesture();
            }
        }
        let by = response.drag_delta();
        if let Some(mut drag) = self.dragging
            && let Some(now) = response.interact_pointer_pos()
            && by != Vec2::ZERO
            && response.dragged_by(drag.button)
            // The image must stay while something is drawn on it.
            && (main_button || drag.button != PointerButton::Primary)
        {
            let scale = f64::from(ui.pixels_per_point());
            let command = match drag.tool {
                MouseTool::Window if self.window_over(by) => None,
                MouseTool::Window => Some(self.drag_window(by.x.into(), by.y.into())),
                MouseTool::Move => Some(Command::Pan {
                    dx: f64::from(by.x) * scale,
                    dy: f64::from(by.y) * scale,
                }),
                MouseTool::Zoom => {
                    let anchor = if scrolling.at_pointer {
                        let at = drag.from - cell.min;
                        [at.x, at.y].map(|v| f64::from(v) * scale)
                    } else {
                        self.viewport.middle()
                    };
                    Some(Command::ZoomAbout {
                        factor: f64::from((-by.y / ZOOM).exp()),
                        anchor,
                    })
                }
                MouseTool::Rotate => {
                    let angle = turned(cell.center(), now - by, now);
                    (angle != 0.0).then_some(Command::Rotate(angle))
                }
                MouseTool::Scroll => {
                    // Half of the view goes through the whole series.
                    let part = by.x / cell.width() + by.y / cell.height();
                    drag.steps += part * 2.0 * self.viewport.frame_count() as f32;
                    let whole = drag.steps.trunc();
                    drag.steps -= whole;
                    (whole != 0.0).then_some(Command::Scroll(whole as i64))
                }
            };
            if let Some(command) = command {
                self.apply(command);
            }
            self.dragging = Some(drag);
        }
        if let Some(drag) = self.dragging {
            ui.ctx().set_cursor_icon(drag.tool.cursor());
        }
        if response.drag_stopped() {
            self.viewport.end_gesture();
            self.dragging = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_fast_wheel_skips_images() {
        // Five notches in a second, then forty.
        let mut slow = Turning::default();
        let images = (0..10).map(|i| slow.images(1.0, f64::from(i) * 0.2));
        assert_eq!(images.sum::<f32>(), 10.0);
        let mut fast = Turning::default();
        let images = |fast: &mut Turning, from: f64, by: f32| {
            let at = |i: i32| from + f64::from(i) * 0.025;
            (0..8).map(|i| fast.images(by, at(i))).collect::<Vec<_>>()
        };
        let on = images(&mut fast, 0.0, 1.0);
        assert_eq!(on[0], 1.0);
        assert!(on[7] >= 3.0 && on[7] <= 4.0, "{on:?}");
        // The other way round, and after a pause, it begins with one image.
        assert_eq!(images(&mut fast, 0.2, -1.0)[0], -1.0);
        assert_eq!(images(&mut fast, 9.0, -1.0)[0], -1.0);
    }
    use eframe::egui::pos2;

    #[test]
    fn keys_come_before_the_choice_for_a_button() {
        let buttons = Buttons {
            left: MouseTool::Scroll,
            right: MouseTool::Rotate,
        };
        let (left, right) = (PointerButton::Primary, PointerButton::Secondary);
        let none = Modifiers::NONE;
        assert_eq!(buttons.tool(left, none), MouseTool::Scroll);
        assert_eq!(buttons.tool(right, none), MouseTool::Rotate);
        assert_eq!(buttons.tool(PointerButton::Middle, none), MouseTool::Move);
        for button in [left, right] {
            for (keys, tool) in [
                (Modifiers::ALT, MouseTool::Window),
                (Modifiers::SHIFT, MouseTool::Zoom),
                (Modifiers::COMMAND, MouseTool::Move),
                (Modifiers::COMMAND | Modifiers::ALT, MouseTool::Rotate),
            ] {
                assert_eq!(buttons.tool(button, keys), tool);
            }
        }
    }

    #[test]
    fn the_image_turns_with_the_pointer() {
        let middle = pos2(100.0, 100.0);
        let quarter = turned(middle, pos2(150.0, 100.0), pos2(100.0, 150.0));
        assert!((quarter - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
        assert!(turned(middle, pos2(150.0, 100.0), pos2(150.0, 90.0)) < 0.0);
        assert_eq!(turned(middle, pos2(101.0, 100.0), pos2(100.0, 101.0)), 0.0);
    }
}
