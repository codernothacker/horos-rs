//! Colours, type and the few widgets of our own. Everything about the look is here.

use eframe::egui::containers::menu::is_in_menu;
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Galley, Margin,
    Painter, Pos2, Rect, Response, Role, Sense, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui,
    WidgetInfo, WidgetText, pos2, vec2,
};
use std::sync::Arc;

// The grey of the Mac in its dark look. The images are the brightest there is.

/// Behind the images. Nothing else is black.
pub const IMAGE: Color32 = Color32::BLACK;
/// Lists and thumbnails.
pub const WELL: Color32 = Color32::from_rgb(0x1e, 0x1e, 0x1e);
/// Every second line of a list.
pub const STRIPE: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
/// Bars and panels. The main window starts with this colour, so nothing there fills an area
/// with it: each layer over the whole window costs a software adapter tens of milliseconds.
pub const PANEL: Color32 = Color32::from_rgb(0x36, 0x36, 0x36);
/// Controls on a panel, and hovered rows.
pub const RAISED: Color32 = Color32::from_rgb(0x4d, 0x4d, 0x4d);
pub const HOVER: Color32 = Color32::from_rgb(0x5a, 0x5a, 0x5a);
/// A tool that is on or held down.
pub const PRESSED: Color32 = Color32::from_rgb(0x74, 0x74, 0x74);
pub const LINE: Color32 = Color32::from_rgb(0x4a, 0x4a, 0x4a);
pub const TEXT: Color32 = Color32::from_rgb(0xe4, 0xe4, 0xe4);
pub const DIM: Color32 = Color32::from_rgb(0xa8, 0xa8, 0xa8);
/// Marks, and what has the keyboard.
pub const ACCENT: Color32 = Color32::from_rgb(0x4c, 0xa3, 0xff);
/// Behind the chosen line of a list. White is readable on it.
pub const SELECTED: Color32 = Color32::from_rgb(0x00, 0x58, 0xd0);
pub const WARN: Color32 = Color32::from_rgb(0xe8, 0xb4, 0x58);
pub const ERROR: Color32 = Color32::from_rgb(0xf2, 0x8b, 0x7a);
/// Text on images.
pub const ANNOTATION: Color32 = Color32::WHITE;

/// The type sizes of the Mac: lists and controls, and what is below icons and in small
/// controls.
pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 11.0;
/// Of a list.
pub const ROW: f32 = 20.0;
pub const CONTROL: f32 = 24.0;
pub const RADIUS: CornerRadius = CornerRadius::same(4);

pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// For the studies in the list. The normal one where the system has none.
const BOLD: &str = "bold";

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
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
    // The font of the system reads best at small sizes. Its absence is no problem.
    let (normal, bold): (&[&str], &[&str]) = if cfg!(windows) {
        (
            &[r"C:\Windows\Fonts\segoeui.ttf"],
            &[
                r"C:\Windows\Fonts\seguisb.ttf",
                r"C:\Windows\Fonts\segoeuib.ttf",
            ],
        )
    } else {
        (
            &["/System/Library/Fonts/SFNS.ttf"],
            &["/System/Library/Fonts/Supplemental/Arial Bold.ttf"],
        )
    };
    let mut fonts = FontDefinitions::default();
    let mut names = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut add = |name: &str, files: &[&str]| {
        let bytes = files.iter().find_map(|f| std::fs::read(f).ok())?;
        let data = Arc::new(FontData::from_owned(bytes));
        fonts.font_data.insert(name.into(), data);
        Some(name.to_owned())
    };
    if let Some(name) = add("system-ui", normal) {
        names.insert(0, name);
    }
    let heavy = add("system-ui-bold", bold);
    fonts
        .families
        .insert(FontFamily::Proportional, names.clone());
    // Letters that it does not have come from the normal one.
    let heavy = heavy.into_iter().chain(names).collect();
    fonts.families.insert(FontFamily::Name(BOLD.into()), heavy);
    ctx.set_fonts(fonts);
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

/// The main action of a bar: icon and words.
pub fn action(ui: &mut Ui, icon: impl Symbol, text: &str) -> Response {
    let galley = line(ui, text, BODY, TEXT, 400.0);
    let size = vec2(galley.size().x + 38.0, CONTROL);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    let fill = if response.hovered() { HOVER } else { RAISED };
    ui.painter().rect_filled(rect, RADIUS, fill);
    let place = pos2(rect.left() + 17.0, rect.center().y);
    icon.draw(ui.painter(), place, ACCENT);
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
