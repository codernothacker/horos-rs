//! Colours, type and the few widgets of our own. Everything about the look is here.

use crate::look;
use eframe::egui::containers::menu::is_in_menu;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Galley, Margin, Painter, Pos2, Rect, Response, Role,
    Sense, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui, WidgetInfo, WidgetText, pos2, vec2,
};
use std::sync::Arc;

// Of the windows and lists that do not float, see [`look`] for the rest. The images are the
// brightest there is.

/// Behind the images. Nothing else is black.
pub const IMAGE: Color32 = Color32::BLACK;
/// Lists and thumbnails.
pub const WELL: Color32 = Color32::from_rgb(0x11, 0x14, 0x1b);
/// Every second line of a list.
pub const STRIPE: Color32 = Color32::from_rgb(0x16, 0x1a, 0x22);
/// Bars and panels. The main window starts with this colour, so nothing there fills an area
/// with it: each layer over the whole window costs a software adapter tens of milliseconds.
pub const PANEL: Color32 = Color32::from_rgb(0x1a, 0x1e, 0x27);
/// Controls on a panel, and hovered rows.
pub const RAISED: Color32 = Color32::from_rgb(0x2c, 0x32, 0x3e);
pub const HOVER: Color32 = Color32::from_rgb(0x3a, 0x42, 0x50);
/// A tool that is on or held down.
pub const PRESSED: Color32 = Color32::from_rgb(0x4c, 0x56, 0x68);
pub const LINE: Color32 = Color32::from_rgb(0x2f, 0x35, 0x41);
pub const TEXT: Color32 = look::INK;
pub const DIM: Color32 = look::DIM;
/// Marks, and what has the keyboard.
pub const ACCENT: Color32 = Color32::from_rgb(0x7d, 0xb4, 0xff);
/// Behind the chosen line of a list. White is readable on it.
pub const SELECTED: Color32 = Color32::from_rgb(0x2f, 0x52, 0x8f);
pub const WARN: Color32 = look::WARN;
pub const ERROR: Color32 = Color32::from_rgb(0xf2, 0x8b, 0x7a);
/// The frame of the view that is used, among several.
pub const ACTIVE: Color32 = Color32::from_rgb(222, 22, 22);
/// The frame of key images.
pub const KEY: Color32 = Color32::from_rgb(255, 255, 0);
/// Rulers on images.
pub const RULER: Color32 = Color32::from_rgb(0, 255, 0);
/// Where another plane cuts an image.
pub const CUT: Color32 = Color32::from_rgb(0, 190, 0);
pub const ANNOTATION: Color32 = Color32::WHITE;

/// The type sizes: lists and controls, and what is below icons and in small
/// controls.
pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 11.0;
/// Of a list.
pub const ROW: f32 = 20.0;
pub const CONTROL: f32 = 24.0;
pub const RADIUS: CornerRadius = CornerRadius::same(7);

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// For the studies in the list.
pub fn bold(size: f32) -> FontId {
    look::text(size, look::Weight::Semi)
}

pub fn program_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    egui::IconData {
        rgba: crate::icon::rgba(SIZE),
        width: SIZE,
        height: SIZE,
    }
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(look::fonts());
    // Images are judged in the dark, whatever the system uses.
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Small, font(SMALL)),
            (TextStyle::Body, font(BODY)),
            (TextStyle::Button, font(BODY)),
            (TextStyle::Heading, font(16.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        style.animation_time = 0.0;
        let s = &mut style.spacing;
        s.item_spacing = vec2(6.0, 4.0);
        s.button_padding = vec2(9.0, 4.0);
        s.interact_size = vec2(28.0, CONTROL);
        s.menu_margin = Margin::same(4);
        s.scroll = egui::style::ScrollStyle::solid();
        s.scroll.bar_width = 9.0;
        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = RADIUS;
        v.menu_corner_radius = RADIUS;
        v.extreme_bg_color = WELL;
        v.faint_bg_color = WELL;
        v.selection.bg_fill = SELECTED;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.warn_fg_color = WARN;
        v.error_fg_color = ERROR;
        for (w, fill, line, text) in [
            (&mut v.widgets.noninteractive, PANEL, LINE, TEXT),
            (&mut v.widgets.inactive, RAISED, RAISED, TEXT),
            (&mut v.widgets.hovered, HOVER, HOVER, Color32::WHITE),
            (&mut v.widgets.active, SELECTED, ACCENT, Color32::WHITE),
            (&mut v.widgets.open, HOVER, HOVER, Color32::WHITE),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, line);
            w.fg_stroke = Stroke::new(1.0, text);
            w.corner_radius = RADIUS;
            w.expansion = 0.0;
        }
    });
}

pub fn dock_style(ui: &Ui) -> egui_dock::Style {
    let mut s = egui_dock::Style::from_egui(ui.style());
    s.main_surface_border_stroke = Stroke::NONE;
    s.separator.width = 2.0;
    s.separator.color_idle = LINE;
    s.separator.color_hovered = ACCENT;
    s.separator.color_dragged = ACCENT;
    s.tab_bar.bg_fill = WELL;
    s.tab_bar.hline_color = LINE;
    s.tab_bar.height = 28.0;
    // It is hidden by the program, and not for the user to bring back.
    s.buttons.show_tab_bar_size = 0.0;
    s.buttons.show_tab_bar_hover_expand = 0.0;
    s.buttons.show_tab_bar_color = Color32::TRANSPARENT;
    s.buttons.show_tab_bar_active_color = Color32::TRANSPARENT;
    s.tab.tab_body.hidden_tab_bar_drag_height = Some(0.0);
    s.tab_bar.corner_radius = CornerRadius::ZERO;
    s.tab.tab_body.inner_margin = Margin::ZERO;
    s.tab.tab_body.stroke = Stroke::NONE;
    s.tab.tab_body.corner_radius = CornerRadius::ZERO;
    s.tab.tab_body.bg_fill = Color32::TRANSPARENT;
    let t = &mut s.tab;
    for (look, fill, text) in [
        (&mut t.active, PANEL, TEXT),
        (&mut t.focused, PANEL, Color32::WHITE),
        (&mut t.hovered, RAISED, Color32::WHITE),
        (&mut t.inactive, WELL, DIM),
        (&mut t.active_with_kb_focus, PANEL, Color32::WHITE),
        (&mut t.focused_with_kb_focus, PANEL, Color32::WHITE),
        (&mut t.inactive_with_kb_focus, WELL, TEXT),
    ] {
        look.bg_fill = fill;
        look.text_color = text;
        look.outline_color = LINE;
        look.corner_radius = CornerRadius::ZERO;
    }
    s.overlay.selection_color = ACCENT.gamma_multiply(0.35);
    s
}

/// A bar with controls in one row. Own windows start black, not with [`PANEL`].
pub fn bar(own_window: bool) -> egui::Frame {
    let fill = if own_window {
        PANEL
    } else {
        Color32::TRANSPARENT
    };
    egui::Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(8, 5))
}

pub fn well() -> egui::Frame {
    egui::Frame::new().fill(WELL)
}

/// One line that ends in "…" when it does not fit.
pub fn line(
    ui: &Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let text: WidgetText = egui::RichText::new(text).size(size).color(color).into();
    text.into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(0.0),
        TextStyle::Body,
    )
}

/// As [`line`], in heavy letters.
pub fn bold_line(
    ui: &Ui,
    text: impl Into<String>,
    size: f32,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let text: WidgetText = egui::RichText::new(text)
        .font(bold(size))
        .color(color)
        .into();
    text.into_galley(
        ui,
        Some(TextWrapMode::Truncate),
        width.max(0.0),
        TextStyle::Body,
    )
}

/// Small framed text on an image or bar.
pub fn chip(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font(SMALL), color);
    let size = vec2(galley.size().x + 12.0, 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter().rect_stroke(
        rect,
        RADIUS,
        Stroke::new(1.0, color.gamma_multiply(0.55)),
        StrokeKind::Inside,
    );
    let at = rect.center() - galley.size() / 2.0;
    ui.painter().galley(at, galley, color);
    response
}

/// An icon. Features define their own, see `viewer/icons.rs`.
pub trait Symbol {
    /// Drawn from lines, so that it is sharp at every display scale. It has about 15 x 13
    /// points around `center`.
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32);

    /// The larger side of its drawing, for those that are drawn for a larger place.
    fn extent(&self) -> f32 {
        16.0
    }
}

pub fn icon_stroke(color: Color32) -> Stroke {
    Stroke::new(1.3, color)
}

/// The cross for closing and clearing.
pub struct Close;

impl Symbol for Close {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let d = vec2(4.0, 4.0);
        let e = vec2(4.0, -4.0);
        let stroke = icon_stroke(color);
        painter.line_segment([center - d, center + d], stroke);
        painter.line_segment([center - e, center + e], stroke);
    }
}

/// A square button. `hint` is its name for screen readers and tests, and its tooltip. In a
/// menu it is a line with these words.
pub fn tool(ui: &mut Ui, icon: impl Symbol, on: bool, hint: &str) -> Response {
    let words = is_in_menu(ui).then(|| line(ui, hint, BODY, TEXT, 360.0));
    let size = match &words {
        Some(words) => vec2(words.size().x + 42.0, CONTROL),
        None => vec2(30.0, CONTROL),
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, hint));
    let (fill, color) = match () {
        _ if !enabled => (Color32::TRANSPARENT, DIM.gamma_multiply(0.5)),
        _ if on || response.is_pointer_button_down_on() => (PRESSED, Color32::WHITE),
        _ if response.hovered() => (HOVER, Color32::WHITE),
        _ => (Color32::TRANSPARENT, TEXT),
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    if response.has_focus() {
        let line = Stroke::new(1.0, ACCENT);
        ui.painter()
            .rect_stroke(rect, RADIUS, line, StrokeKind::Inside);
    }
    if let Some(words) = words {
        icon.draw(
            ui.painter(),
            pos2(rect.left() + 17.0, rect.center().y),
            color,
        );
        let at = pos2(rect.left() + 34.0, rect.center().y - words.size().y / 2.0);
        ui.painter()
            .galley_with_override_text_color(at, words, color);
    } else {
        icon.draw(ui.painter(), rect.center(), color);
    }
    response.on_hover_text(hint)
}

/// Thin divider between groups of tools.
pub fn gap(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, CONTROL), Sense::hover());
    let y = rect.shrink2(vec2(0.0, 5.0)).y_range();
    ui.painter()
        .vline(rect.center().x, y, Stroke::new(1.0, LINE));
}

/// Fills what the `images` leave free of `area`. A software adapter needs as long for a pixel
/// that an image covers afterwards as for one that is seen.
pub fn fill_around(ui: &Ui, area: Rect, images: &[Rect], color: Color32) {
    for rect in around(area, images) {
        ui.painter().rect_filled(rect, 0.0, color);
    }
}

/// What is left of `area` without the `images`.
pub fn around(area: Rect, images: &[Rect]) -> Vec<Rect> {
    let mut free = vec![area];
    for image in images {
        let mut left = Vec::new();
        for r in free {
            let both = r.intersect(*image);
            if !both.is_positive() {
                left.push(r);
                continue;
            }
            left.extend([
                r.with_max_y(both.top()),
                r.with_min_y(both.bottom()),
                Rect::from_min_max(pos2(r.left(), both.top()), both.left_bottom()),
                Rect::from_min_max(both.right_top(), pos2(r.right(), both.bottom())),
            ]);
        }
        left.retain(|r| r.is_positive());
        free = left;
    }
    free
}

/// `fraction` is `None` while the end is not known.
pub fn progress(ui: &mut Ui, width: f32, fraction: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, RAISED);
    let part = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * part, rect.height()));
    ui.painter().rect_filled(done, 2.0, ACCENT);
}

/// Message in the middle of an empty area.
pub fn notice(ui: &Ui, rect: Rect, title: &str, detail: &str, color: Color32) {
    let painter = ui.painter_at(rect);
    let width = (rect.width() - 24.0).clamp(40.0, 460.0);
    let layout = |text: &str, size, color| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font(size), color, width);
        job.halign = egui::Align::Center;
        painter.layout_job(job)
    };
    // Painted text means nothing to a screen reader.
    let spoken = ui.interact(rect, ui.scope_id().with(title), Sense::hover());
    spoken.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{title}. {detail}")));
    let title = layout(title, 14.0, color);
    let detail = layout(detail, BODY - 0.5, DIM);
    let height = title.size().y + 6.0 + detail.size().y;
    let top = pos2(rect.center().x, rect.center().y - height / 2.0);
    let next = top + vec2(0.0, title.size().y + 6.0);
    painter.galley(top, title, color);
    painter.galley(next, detail, DIM);
}
