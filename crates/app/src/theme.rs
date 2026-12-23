//! Colours, type and the few widgets of our own. Everything about the look is here.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId,
    Galley, Margin, Painter, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind,
    TextStyle, TextWrapMode, Ui, Vec2, WidgetInfo, WidgetText, pos2, vec2,
};
use std::sync::Arc;

/// Behind the images. Nothing else is black.
pub const IMAGE: Color32 = Color32::BLACK;
/// Lists and thumbnails.
pub const WELL: Color32 = Color32::from_rgb(0x12, 0x14, 0x17);
/// Bars and panels. The main window starts with this colour, so nothing there fills an area
/// with it: each layer over the whole window costs a software adapter tens of milliseconds.
pub const PANEL: Color32 = Color32::from_rgb(0x1b, 0x1e, 0x22);
/// Controls on a panel, and hovered rows.
pub const RAISED: Color32 = Color32::from_rgb(0x27, 0x2b, 0x30);
pub const HOVER: Color32 = Color32::from_rgb(0x32, 0x37, 0x3d);
pub const LINE: Color32 = Color32::from_rgb(0x30, 0x35, 0x3b);
pub const TEXT: Color32 = Color32::from_rgb(0xd8, 0xdc, 0xe0);
pub const DIM: Color32 = Color32::from_rgb(0x94, 0x9c, 0xa5);
/// Selection and the active image.
pub const ACCENT: Color32 = Color32::from_rgb(0x6c, 0xb0, 0xc4);
pub const SELECTED: Color32 = Color32::from_rgb(0x22, 0x44, 0x50);
pub const WARN: Color32 = Color32::from_rgb(0xe0, 0xae, 0x55);
pub const ERROR: Color32 = Color32::from_rgb(0xe5, 0x82, 0x72);
/// Text on images.
pub const ANNOTATION: Color32 = Color32::from_rgb(0xe6, 0xdf, 0xc8);

pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 11.5;
pub const ROW: f32 = 24.0;
pub const CONTROL: f32 = 26.0;
const RADIUS: CornerRadius = CornerRadius::same(3);

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn apply(ctx: &egui::Context) {
    // The font of the system reads best at small sizes. Its absence is no problem.
    let files: &[&str] = if cfg!(windows) {
        &[r"C:\Windows\Fonts\segoeui.ttf"]
    } else {
        &["/System/Library/Fonts/SFNS.ttf"]
    };
    if let Some(bytes) = files.iter().find_map(|f| std::fs::read(f).ok()) {
        let mut fonts = FontDefinitions::default();
        fonts
            .font_data
            .insert("system-ui".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system-ui".into());
        ctx.set_fonts(fonts);
    }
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
        v.selection.stroke = Stroke::new(1.0, ACCENT);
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

/// Text that stays readable on any image.
pub fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font(size), color);
    let rect = align.anchor_size(at, galley.size());
    let px = 1.0 / painter.pixels_per_point();
    let shadow = Color32::from_black_alpha(230);
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        painter.galley_with_override_text_color(rect.min + vec2(x, y) * px, galley.clone(), shadow);
    }
    painter.galley(rect.min, galley, color);
    rect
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Grid(u32, u32),
    Rotate,
    FlipHorizontal,
    FlipVertical,
    Invert,
    Fit,
    Actual,
    Reset,
    OwnWindow,
    Dock,
    Folder,
    Close,
    Text,
}

/// Drawn from lines, so that it is sharp at every display scale.
fn draw_icon(painter: &Painter, center: Pos2, icon: Icon, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    let at = |x: f32, y: f32| center + vec2(x, y);
    let frame = Rect::from_center_size(center, vec2(15.0, 13.0));
    let open = |points: Vec<Pos2>| {
        painter.add(Shape::line(points, stroke));
    };
    let filled = |points: Vec<Pos2>| {
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    };
    match icon {
        Icon::Grid(rows, columns) => {
            painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
            for c in 1..columns {
                let x = frame.left() + frame.width() * c as f32 / columns as f32;
                painter.vline(x, frame.y_range(), stroke);
            }
            for r in 1..rows {
                let y = frame.top() + frame.height() * r as f32 / rows as f32;
                painter.hline(frame.x_range(), y, stroke);
            }
        }
        Icon::Rotate => {
            let arc = |i: i32| {
                let a = (-60.0 + 28.0 * i as f32).to_radians();
                at(6.0 * a.cos(), 6.0 * a.sin())
            };
            open((0..=10).map(arc).collect());
            filled(vec![at(-1.0, -6.6), at(4.6, -8.2), at(4.4, -2.6)]);
        }
        Icon::FlipHorizontal => {
            painter.add(Shape::dashed_line(
                &[at(0.0, -7.0), at(0.0, 7.0)],
                stroke,
                2.0,
                2.0,
            ));
            filled(vec![at(-2.5, -5.0), at(-2.5, 5.0), at(-8.0, 5.0)]);
            painter.add(Shape::closed_line(
                vec![at(2.5, -5.0), at(2.5, 5.0), at(8.0, 5.0)],
                stroke,
            ));
        }
        Icon::FlipVertical => {
            painter.add(Shape::dashed_line(
                &[at(-7.5, 0.0), at(7.5, 0.0)],
                stroke,
                2.0,
                2.0,
            ));
            filled(vec![at(-5.0, -2.5), at(5.0, -2.5), at(5.0, -7.5)]);
            painter.add(Shape::closed_line(
                vec![at(-5.0, 2.5), at(5.0, 2.5), at(5.0, 7.5)],
                stroke,
            ));
        }
        Icon::Invert => {
            painter.circle_stroke(center, 6.5, stroke);
            let half = |i: i32| {
                let a = (90.0 + 15.0 * i as f32).to_radians();
                at(6.5 * a.cos(), 6.5 * a.sin())
            };
            filled((0..=12).map(half).collect());
        }
        Icon::Fit => {
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                open(vec![
                    at(7.0 * sx, 2.5 * sy),
                    at(7.0 * sx, 6.0 * sy),
                    at(3.0 * sx, 6.0 * sy),
                ]);
            }
        }
        Icon::Actual => {
            painter.text(center, Align2::CENTER_CENTER, "1:1", font(12.0), color);
        }
        Icon::Reset => {
            let arc = |i: i32| {
                let a = (-120.0 - 28.0 * i as f32).to_radians();
                at(6.0 * a.cos(), 6.0 * a.sin())
            };
            open((0..=10).map(arc).collect());
            filled(vec![at(1.0, -6.6), at(-4.6, -8.2), at(-4.4, -2.6)]);
            painter.circle_filled(center, 1.6, color);
        }
        Icon::OwnWindow | Icon::Dock => {
            open(vec![
                at(-1.0, -6.0),
                at(-7.0, -6.0),
                at(-7.0, 6.5),
                at(5.5, 6.5),
                at(5.5, 1.0),
            ]);
            let (from, to) = (at(-2.0, 1.5), at(6.5, -7.0));
            let (tail, tip) = if icon == Icon::OwnWindow {
                (from, to)
            } else {
                (to, from)
            };
            let s = if icon == Icon::OwnWindow { -1.0 } else { 1.0 };
            open(vec![tail, tip]);
            open(vec![
                tip + vec2(4.5 * s, 0.0),
                tip,
                tip - vec2(0.0, 4.5 * s),
            ]);
        }
        Icon::Folder => {
            painter.add(Shape::closed_line(
                vec![
                    at(-7.5, -5.5),
                    at(-2.5, -5.5),
                    at(-1.0, -3.5),
                    at(7.5, -3.5),
                    at(7.5, 6.0),
                    at(-7.5, 6.0),
                ],
                stroke,
            ));
        }
        Icon::Close => {
            open(vec![at(-4.0, -4.0), at(4.0, 4.0)]);
            open(vec![at(4.0, -4.0), at(-4.0, 4.0)]);
        }
        Icon::Text => {
            painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
            painter.hline(
                (frame.left() + 3.0)..=(center.x + 1.0),
                center.y - 2.5,
                stroke,
            );
            painter.hline(
                (frame.left() + 3.0)..=(center.x - 1.0),
                center.y + 1.5,
                stroke,
            );
        }
    }
}

/// A square button. `hint` is its name for screen readers and tests, and its tooltip.
pub fn tool(ui: &mut Ui, icon: Icon, on: bool, hint: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(30.0, CONTROL), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, hint));
    let (fill, color) = match () {
        _ if !enabled => (Color32::TRANSPARENT, DIM.gamma_multiply(0.5)),
        _ if on => (SELECTED, Color32::WHITE),
        _ if response.is_pointer_button_down_on() => (SELECTED, Color32::WHITE),
        _ if response.hovered() => (HOVER, Color32::WHITE),
        _ => (Color32::TRANSPARENT, TEXT),
    };
    ui.painter().rect_filled(rect, RADIUS, fill);
    if response.has_focus() {
        let line = Stroke::new(1.0, ACCENT);
        ui.painter()
            .rect_stroke(rect, RADIUS, line, StrokeKind::Inside);
    }
    draw_icon(ui.painter(), rect.center(), icon, color);
    response.on_hover_text(hint)
}

/// The main action of a bar: icon and words.
pub fn action(ui: &mut Ui, icon: Icon, text: &str) -> Response {
    let galley = line(ui, text, BODY, TEXT, 400.0);
    let size = vec2(galley.size().x + 38.0, CONTROL);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let fill = if response.hovered() { HOVER } else { RAISED };
    ui.painter().rect_filled(rect, RADIUS, fill);
    draw_icon(
        ui.painter(),
        pos2(rect.left() + 17.0, rect.center().y),
        icon,
        ACCENT,
    );
    let at = pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, TEXT);
    response
}

/// Thin divider between groups of tools.
pub fn gap(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, CONTROL), Sense::hover());
    let y = rect.shrink2(vec2(0.0, 5.0)).y_range();
    ui.painter()
        .vline(rect.center().x, y, Stroke::new(1.0, LINE));
}

/// `fraction` is `None` while the end is not known.
pub fn progress(ui: &mut Ui, width: f32, fraction: Option<f32>) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2.0, RAISED);
    let part = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * part, rect.height()));
    ui.painter().rect_filled(done, 2.0, ACCENT);
}

pub struct Card<'a> {
    pub picture: Option<&'a egui::TextureHandle>,
    /// Shown while there is no picture.
    pub placeholder: &'a str,
    pub title: &'a str,
    pub detail: &'a str,
    pub selected: bool,
}

pub const CARD: Vec2 = vec2(124.0, 150.0);

/// A series: picture, description and number of images.
pub fn card(ui: &mut Ui, card: &Card) -> Response {
    let (rect, response) = ui.allocate_exact_size(CARD, Sense::click_and_drag());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            true,
            card.selected,
            format!("{} {}", card.title, card.detail),
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let fill = match () {
        _ if card.selected => SELECTED,
        _ if response.hovered() => HOVER,
        _ => PANEL,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, RADIUS, fill);
    let image = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(116.0, 108.0));
    painter.rect_filled(image, 2.0, IMAGE);
    match card.picture {
        Some(texture) => {
            let size = texture.resolution_vec2();
            let scale = (image.width() / size.x).min(image.height() / size.y);
            let place = Rect::from_center_size(image.center(), size * scale);
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(texture.id(), place, uv, Color32::WHITE);
        }
        None => {
            painter.text(
                image.center(),
                Align2::CENTER_CENTER,
                card.placeholder,
                font(SMALL),
                DIM,
            );
        }
    }
    let title = line(ui, card.title, SMALL, TEXT, rect.width() - 10.0);
    let detail = line(ui, card.detail, SMALL, DIM, rect.width() - 10.0);
    painter.galley(pos2(rect.left() + 5.0, image.bottom() + 4.0), title, TEXT);
    painter.galley(pos2(rect.left() + 5.0, image.bottom() + 19.0), detail, DIM);
    response.on_hover_cursor(CursorIcon::PointingHand)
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
