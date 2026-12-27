//! Where the control is that a step is about. The windows tell it while they draw, by the names
//! that their toolbars have in the settings, and never by a place. Nothing is noted, and nothing
//! costs time, while no step asks for it.

use super::chapters::{IMAGES, Target};
use crate::overflow::MORE;
use crate::theme;
use eframe::egui::{Context, Id, LayerId, Order, Rect, Stroke, StrokeKind, Ui, ViewportId};
use std::cell::RefCell;

/// In this window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub window: ViewportId,
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Marks {
    pub target: Option<Target>,
    /// The toolbar that is being drawn.
    bar: Option<&'static str>,
    /// The control itself.
    pub it: Option<Spot>,
    /// The button of the menu that has it, when the window has no room for it.
    pub more: Option<Spot>,
}

impl Marks {
    /// What the ring is drawn around.
    pub fn best(&self) -> Option<Spot> {
        self.it.or(self.more)
    }

    pub fn is_in_menu(&self) -> bool {
        self.it.is_none() && self.more.is_some()
    }
}

thread_local! {
    /// All windows are drawn on one thread.
    static MARKS: RefCell<Marks> = RefCell::default();
}

/// Before the windows are drawn. Gives what they told in the pass before.
pub fn begin(target: Option<Target>) -> Marks {
    let new = Marks {
        target,
        ..Marks::default()
    };
    MARKS.replace(new)
}

pub fn now() -> Marks {
    MARKS.with_borrow(|m| *m)
}

fn is_wanted(bar: &str, key: &str) -> bool {
    MARKS.with_borrow(|m| {
        m.target
            .is_some_and(|t| t.bar == bar && (t.key == key || key == MORE))
    })
}

/// An area or a control of a window is here.
pub fn seen(ui: &Ui, bar: &'static str, key: &'static str, rect: Rect) {
    if !is_wanted(bar, key) || ui.is_sizing_pass() || !ui.is_visible() {
        return;
    }
    // A part that is scrolled away or cut off cannot be used.
    seen_at(ui.ctx(), bar, key, rect.intersect(ui.clip_rect()));
}

/// The same for a window that is drawn by itself.
pub fn seen_at(ctx: &Context, bar: &'static str, key: &'static str, rect: Rect) {
    if !is_wanted(bar, key) {
        return;
    }
    if rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let spot = Some(Spot {
        window: ctx.viewport_id(),
        rect,
    });
    MARKS.with_borrow_mut(|m| match (key, m.it) {
        (MORE, _) => m.more = spot,
        // Two studies side by side have one ring around both.
        (_, Some(it)) if bar == IMAGES && it.window == ctx.viewport_id() => {
            let rect = it.rect.union(rect);
            m.it = Some(Spot { rect, ..it });
        }
        _ => m.it = spot,
    });
}

/// While a toolbar draws itself with means that do not know its name.
pub fn within<R>(bar: &'static str, draw: impl FnOnce() -> R) -> R {
    let before = MARKS.with_borrow_mut(|m| m.bar.replace(bar));
    let drawn = draw();
    MARKS.with_borrow_mut(|m| m.bar = before);
    drawn
}

/// The button of such a toolbar for what has no room.
pub fn seen_more(ui: &Ui, rect: Rect) {
    if let Some(bar) = MARKS.with_borrow(|m| m.bar) {
        seen(ui, bar, MORE, rect);
    }
}

/// Draws one item of a toolbar, and notes where it is.
pub fn around<R>(
    ui: &mut Ui,
    bar: &'static str,
    key: &'static str,
    draw: impl FnOnce(&mut Ui) -> R,
) -> R {
    if !is_wanted(bar, key) {
        return draw(ui);
    }
    let (before, along) = (ui.cursor(), ui.layout().is_horizontal());
    let drawn = draw(ui);
    let (after, gap, whole) = (ui.cursor(), ui.spacing().item_spacing, ui.min_rect());
    let rect = if along {
        let right = after.left() - gap.x;
        Rect::from_x_y_ranges(before.left()..=right, whole.y_range())
    } else {
        let bottom = after.top() - gap.y;
        Rect::from_x_y_ranges(whole.x_range(), before.top()..=bottom)
    };
    seen(ui, bar, key, rect);
    drawn
}

/// For the flow: where it is in the main window.
pub fn ring_place() -> Option<Rect> {
    let best = now().best();
    best.filter(|s| s.window == ViewportId::ROOT)
        .map(|s| s.rect)
}

/// The ring in this window. The mouse goes through it.
pub fn ring(ctx: &Context) {
    let spot = now().best().filter(|s| s.window == ctx.viewport_id());
    let Some(Spot { rect, .. }) = spot else {
        return;
    };
    let layer = LayerId::new(Order::Foreground, Id::unique("ring of the guide"));
    let painter = ctx.layer_painter(layer);
    let rect = rect.expand(3.0).intersect(ctx.content_rect().shrink(2.0));
    let round = (rect.height().min(rect.width()) / 2.0).min(14.0);
    // Dark around it, so that it is seen on white bone and on a white button.
    let dark = Stroke::new(5.0, theme::IMAGE.gamma_multiply(0.7));
    painter.rect_stroke(rect, round, dark, StrokeKind::Middle);
    let light = Stroke::new(2.5, theme::ACCENT);
    painter.rect_stroke(rect, round, light, StrokeKind::Middle);
}
