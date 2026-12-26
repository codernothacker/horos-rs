//! Text on images.

use super::Settings;
use super::settings::Annotations;
use crate::look::{self, Weight};
use crate::theme::{self, font};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{Align, Align2, Color32, Galley, Painter, Pos2, Rect, Stroke, pos2, vec2};
use std::sync::Arc;
use viewer_engine::{
    AnnotationField, AnnotationInput, AnnotationLine, COVERED_BY_FILE, Corner, FitLine,
    FrameHeader, Identity, Rect as Area, ViewTransform, Viewport, annotation_field,
    annotation_lines, fit_text, header_edge_labels, person_name, scale_bar, slice_words,
};

/// Text that stays readable on any image, white ones too.
pub fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font(size), color);
    outlined(painter, at, align, galley, color)
}

/// The same for text that is laid out already.
pub fn outlined(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    galley: Arc<Galley>,
    color: Color32,
) -> Rect {
    let rect = align.anchor_size(at, galley.size());
    // Lines that end at the right begin before it.
    let min = rect.min - galley.rect.min.to_vec2();
    // Whole pixels, about a point wide, so that the outline is not washed out.
    let scale = painter.pixels_per_point();
    let px = scale.round().max(1.0) / scale;
    for (x, y) in [
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (1.0, -1.0),
        (-1.0, -1.0),
    ] {
        let at = min + vec2(x, y) * px;
        painter.galley_with_override_text_color(at, Arc::clone(&galley), Color32::BLACK);
    }
    painter.galley(min, galley, color);
    rect
}

/// All of `words`, in as many lines as it takes at this width.
pub fn whole_lines(painter: &Painter, words: &str, size: f32, width: f32) -> Vec<String> {
    let galley = painter.layout(
        words.to_owned(),
        font(size),
        Color32::WHITE,
        width.max(20.0),
    );
    let rows = galley.rows.iter().map(|r| r.text().trim().to_owned());
    rows.filter(|r| !r.is_empty()).collect()
}

/// Whether a tile, or what is left of it, has no room for the usual short texts.
pub fn is_tiny(free: Rect) -> bool {
    free.height() < 130.0 || free.width() < 200.0
}

/// What the images say about their study when they say little.
#[derive(Clone)]
pub struct Title {
    /// The date in words, or "Today".
    pub title: String,
    /// The date.
    pub day: String,
    /// The name, and the ID with the birth date. `None` where it is already, or must not be.
    pub who: Option<(String, String)>,
    pub color: Color32,
    /// What the date and the name of the other study need beside each other. When one has to
    /// write them below each other, both do, so that their texts are level.
    pub other: f32,
    /// Of merged studies: each image says itself which study and whose it is.
    pub by_image: bool,
    /// The images differ by their series and not by the day, so that is large.
    pub series_first: bool,
}

impl Title {
    fn of(&self, header: &FrameHeader) -> Self {
        let text = |v: &Option<String>| v.as_deref().unwrap_or_default().trim().to_owned();
        let file = &header.file;
        let day = text(&file.study_date);
        let title = match look::day_title(&day) {
            none if none.is_empty() => "No study date".into(),
            title => title,
        };
        let name = match person_name(&text(&file.patient_name)) {
            none if none.trim().is_empty() => "No name".into(),
            name => name,
        };
        let about = [
            text(&file.patient_id),
            look::day(&text(&file.patient_birth_date)),
            text(&file.patient_sex),
        ];
        let about: Vec<String> = about.into_iter().filter(|p| !p.is_empty()).collect();
        Self {
            title,
            day: look::day(&day),
            who: self.who.as_ref().map(|_| (name, about.join(", "))),
            ..self.clone()
        }
    }

    /// What the date and the name need beside each other where a tile is so wide.
    pub fn needs(&self, painter: &Painter, width: f32) -> f32 {
        let (large, body) = sizes(width);
        let wide = |words: &str, size, weight| {
            let font = look::text(size, weight);
            let galley = painter.layout_no_wrap(words.to_owned(), font, Color32::WHITE);
            galley.size().x
        };
        let who = self.who.as_ref().map_or(0.0, |(name, about)| {
            wide(name, body, Weight::Semi).max(wide(about, body, Weight::Medium))
        });
        who + wide(&self.title, large, Weight::Bold) + 48.0
    }
}

/// Of the date, and of the other texts.
fn sizes(width: f32) -> (f32, f32) {
    match width {
        w if w >= 480.0 => (look::TITLE, look::NOTE),
        w if w >= 330.0 => (18.0, look::SMALL),
        _ => (13.0, 11.0),
    }
}

/// `words` without their middle where they are too wide: series are often told apart by the end
/// of their description.
fn without_middle(words: &str, width: f32, measure: impl Fn(&str) -> f32) -> String {
    if measure(words) <= width {
        return words.to_owned();
    }
    let all: Vec<char> = words.chars().collect();
    let cut = |keep: usize| {
        let begin: String = all[..keep.div_ceil(2)].iter().collect();
        let end: String = all[all.len() - keep / 2..].iter().collect();
        format!("{}\u{2026}{}", begin.trim_end(), end.trim_start())
    };
    let (mut fits, mut too_many) = (0, all.len());
    while fits + 1 < too_many {
        let keep = usize::midpoint(fits, too_many);
        if measure(&cut(keep)) <= width {
            fits = keep;
        } else {
            too_many = keep;
        }
    }
    cut(fits)
}

/// The time of an image that was acquired on the day of its study, which is told above it
/// already. `None` when nothing is left.
fn without_day(time: &str, day: &str) -> Option<String> {
    let day = day.trim();
    if day.len() != 8 || !day.is_ascii() {
        return Some(time.to_owned());
    }
    let day = format!("{}-{}-{}", &day[..4], &day[4..6], &day[6..]);
    let rest = time.replace(&day, "").replace(":  ", ": ");
    let rest = rest.trim();
    (!rest.is_empty() && !rest.ends_with(':')).then(|| rest.to_owned())
}

#[test]
fn the_day_of_the_study_is_told_once() {
    let short = |time: &str| without_day(time, "20260402");
    assert_eq!(short("2026-04-02 09:10:11").unwrap(), "09:10:11");
    assert_eq!(
        short("Content: 2026-04-02 09:10:11").unwrap(),
        "Content: 09:10:11"
    );
    // Another day than that of the study, for example after midnight.
    assert_eq!(short("2026-04-03 00:10:11").unwrap(), "2026-04-03 00:10:11");
    assert_eq!(short("Study: 2026-04-02"), None);
    assert_eq!(without_day("Study: 1999", "1999").unwrap(), "Study: 1999");
}

/// What is written on one image.
pub struct ImageText<'a> {
    /// Only this, and where, which image and its window. Otherwise the corners have all.
    pub title: Option<&'a Title>,
    /// Its description.
    pub series: String,
    /// What floats above the images.
    pub obstacles: Vec<Rect>,
    /// Where the image begins, which can be beside the controls at the top.
    pub above: f32,
    /// Where the lowest text ends at most.
    pub line: f32,
    /// The texts are as large as for this width at most.
    pub width: f32,
    /// Where nothing else is at the edges.
    pub free: Rect,
    pub header: &'a FrameHeader,
    /// As the image is shown.
    pub viewport: &'a Viewport,
    pub settings: &'a Settings,
    /// Several images of a series side by side do not all repeat who and what it is.
    pub repeated: bool,
    /// Which phase of a series in time, on every image.
    pub phase: Option<String>,
    /// The file has a shutter that hides a part of the image.
    pub covered: bool,
    /// The value under the pointer.
    pub probe: Option<String>,
    /// Its place in the patient, where the short texts have room for it.
    pub pointed: Option<String>,
    /// The name of its window and of its table of colours, when they are not the plain ones.
    pub preset: Option<String>,
    pub clut: Option<String>,
    /// The window of the series on top.
    pub on_top: Option<String>,
    /// Lines above the others at the bottom left.
    pub more: Vec<AnnotationLine>,
    /// Places that something else needs, in points.
    pub taken: Vec<Rect>,
    /// Kept free at the right edge.
    pub right: f32,
    /// Screen pixels per point.
    pub scale: f64,
}

/// Space between texts beside each other.
const GAP: f64 = 6.0;

/// What a click on a text lets the user choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Window,
    Clut,
    Slab,
    OnTop,
}

/// Which image of how many, or which of them are in a thick slab.
pub fn image_number(header: &FrameHeader, viewport: &Viewport) -> String {
    let (frame, count) = (viewport.state().frame, viewport.frame_count());
    match header.slab.as_ref().and_then(|s| s.place(frame, count)) {
        Some((images, thick)) => format!("{images} of {count}, {thick}"),
        None => format!("{} of {count}", frame + 1),
    }
}

/// Whether the texts say all about the thick slab, so that no notice is needed.
pub fn tells_slab(header: &FrameHeader, settings: &Settings) -> bool {
    if header.slab.as_ref().is_none_or(|s| s.is_unusual()) {
        return false;
    }
    match settings.level() {
        Annotations::Simple => true,
        Annotations::Full => {
            let modality = header.file.modality.as_deref();
            settings
                .own
                .texts
                .layout(modality)
                .has(AnnotationField::Image)
        }
        _ => false,
    }
}

impl ImageText<'_> {
    /// The window with its name, and what stands above it.
    pub fn about_window(&self, window: String) -> [Option<String>; 3] {
        let window = match &self.preset {
            Some(name) => format!("{name}, {window}"),
            None => window,
        };
        [Some(window), self.on_top.clone(), self.clut.clone()]
    }

    /// Returns every text that was drawn and its place.
    pub fn draw(&self, painter: &Painter, rect: Rect) -> Vec<(String, Rect)> {
        let Some(view) = self.viewport.view() else {
            return Vec::new();
        };
        if let Some(title) = self.title {
            let own = title.by_image.then(|| title.of(self.header));
            let title = own.as_ref().unwrap_or(title);
            return self.simple(painter, rect, title, &view);
        }
        let rect = self.free;
        let small = rect.width() < 300.0 || rect.height() < 240.0;
        let size = if small { 10.5 } else { 12.0 };
        let step = size + 3.0;
        // Frames are at the edge.
        let mut inner = rect.shrink(8.0);
        inner.max.x -= self.right;
        let width = |text: &str, size: f32| {
            painter
                .layout_no_wrap(text.to_owned(), font(size), theme::ANNOTATION)
                .size()
                .x
        };

        let mut written = Vec::new();
        let mut taken = self.taken.clone();
        taken.extend(self.obstacles.iter().filter(|o| o.intersects(rect)));
        let letters = header_edge_labels(self.header, &view);
        let letter = if small { 12.0 } else { 14.0 };
        // The sides are always there, and make room where a control is.
        let controls: Vec<Rect> = taken.iter().map(|r| r.expand(3.0)).collect();
        let out = Out {
            painter,
            obstacles: &controls,
            written: Vec::new(),
        };
        let mut raised = 0.0;
        for (text, align, step) in [
            (letters.left, Align2::LEFT_CENTER, 1.0),
            (letters.right, Align2::RIGHT_CENTER, 1.0),
            (letters.top, Align2::CENTER_TOP, 1.0),
            (letters.bottom, Align2::CENTER_BOTTOM, -1.0),
        ] {
            if text.is_empty() {
                continue;
            }
            let usual = {
                let galley = painter.layout_no_wrap(text.clone(), font(letter), theme::ANNOTATION);
                align.anchor_size(align.pos_in_rect(&inner), galley.size())
            };
            let at = align.pos_in_rect(&out.make_room(usual, step, inner));
            let place = image_text(painter, at, align, &text, letter, theme::ANNOTATION);
            if align == Align2::CENTER_BOTTOM {
                raised = usual.bottom() - place.bottom();
            }
            taken.push(place);
            written.push((text, place));
        }

        if !self.repeated {
            let (label, places) = self.rulers(&out, rect, size, raised);
            // The rulers have no words, but nothing may cover them either.
            let bare = places
                .iter()
                .filter(|p| label.as_ref().is_none_or(|l| l.1 != **p));
            written.extend(bare.map(|p| (String::new(), *p)));
            taken.extend(places);
            written.extend(label);
        }

        let input = AnnotationInput {
            header: self.header,
            viewport: self.viewport,
            identity: if self.settings.hide_identity {
                Identity::Hide
            } else {
                Identity::Show
            },
        };
        let modality = self.header.file.modality.as_deref();
        let mut layout = self.settings.own.texts.layout(modality);
        if self.repeated {
            layout.retain(|f| f.is_fixed() && !f.is_of_series());
        }
        let [
            mut top_left,
            mut top_right,
            mut bottom_left,
            mut bottom_right,
        ] = annotation_lines(&layout, &input);
        if self.settings.graphic_only {
            for corner in [
                &mut top_left,
                &mut top_right,
                &mut bottom_left,
                &mut bottom_right,
            ] {
                corner.clear();
            }
        }
        let window = annotation_field(AnnotationField::Window, &input);
        for corner in [
            &mut top_left,
            &mut top_right,
            &mut bottom_left,
            &mut bottom_right,
        ] {
            let is_window = |l: &AnnotationLine| Some(&l.text) == window.as_ref();
            let Some(at) = corner.iter().position(is_window) else {
                continue;
            };
            let line = corner.remove(at);
            let all = self.about_window(line.text).into_iter().flatten();
            // From below as in the other corner.
            // The window itself is left out last of them.
            let all = all.enumerate().map(|(i, text)| AnnotationLine {
                text,
                rank: if i == 0 { line.rank } else { 5 },
            });
            let all: Vec<_> = all.collect();
            corner.splice(at..at, all.into_iter().rev());
        }
        // What it says must be readable as a whole, for example why there is no SUV.
        let more = self.more.iter().flat_map(|l| {
            let parts = whole_lines(painter, &l.text, size, inner.width());
            let rank = l.rank;
            let parts = parts.into_iter();
            parts.map(move |text| AnnotationLine { text, rank })
        });
        bottom_left.splice(0..0, more);
        let phase = self.phase.clone();
        // Left out last, after everything but who it is and which image.
        bottom_left.extend(self.covered.then(|| AnnotationLine {
            text: COVERED_BY_FILE.into(),
            rank: 1,
        }));
        bottom_left.extend(phase.map(|text| AnnotationLine { text, rank: 0 }));
        // The value under the pointer comes last, so that the lines above it do not move.
        let probe = self.probe.as_ref();
        if let Some(text) = probe.filter(|_| !self.settings.graphic_only) {
            top_left.push(AnnotationLine {
                text: text.clone(),
                rank: 4,
            });
        }
        let fit = |line: AnnotationLine| FitLine {
            size: [width(&line.text, size).into(), step.into()],
            rank: line.rank,
            text: line.text,
        };
        // Who it is and which image is never cut.
        let whole = |line: AnnotationLine| {
            let wide = line.rank == 0 && width(&line.text, size) > inner.width();
            let parts = match wide {
                true => whole_lines(painter, &line.text, size, inner.width()),
                false => vec![line.text],
            };
            let rank = line.rank;
            let parts = parts.into_iter();
            parts.map(move |text| AnnotationLine { text, rank })
        };
        let lines = [top_left, top_right, bottom_left, bottom_right]
            .map(|l| l.into_iter().flat_map(whole).map(fit).collect());
        let to_area = |r: &Rect| Area {
            x: r.left().into(),
            y: r.top().into(),
            width: r.width().into(),
            height: r.height().into(),
        };
        let taken: Vec<Area> = taken.iter().map(to_area).collect();
        let measure = |text: &str| f64::from(width(text, size));
        for line in fit_text(to_area(&inner), &lines, &taken, GAP, measure) {
            let align = match line.corner {
                Corner::TopLeft | Corner::BottomLeft => Align2::LEFT_TOP,
                Corner::TopRight | Corner::BottomRight => Align2::RIGHT_TOP,
            };
            let r = line.rect;
            let place = Rect::from_min_size(
                pos2(r.x as f32, r.y as f32),
                vec2(r.width as f32, r.height as f32),
            );
            let at = align.pos_in_rect(&place);
            image_text(painter, at, align, &line.text, size, theme::ANNOTATION);
            written.push((line.text, place));
        }
        written
    }

    /// Who and when at the top, how large at the bottom left, which image and its window at the
    /// bottom right.
    fn simple(
        &self,
        painter: &Painter,
        rect: Rect,
        title: &Title,
        view: &ViewTransform,
    ) -> Vec<(String, Rect)> {
        let free = self.free;
        if is_tiny(free) {
            return self.tiny(painter, title, view);
        }
        let (large, body) = sizes(free.width().min(self.width).min(free.height() * 1.6));
        let obstacles: Vec<Rect> = self.obstacles.iter().chain(&self.taken).copied().collect();
        let mut out = Out {
            painter,
            obstacles: &obstacles,
            written: Vec::new(),
        };
        let edge = match large {
            v if v > 20.0 => 14.0,
            v if v > 15.0 => 10.0,
            _ => 7.0,
        };
        let inner = free.shrink(edge);
        let whole = inner.width();
        let line = |words: &str, size, weight, color: Color32, width: f32| {
            let mut job =
                LayoutJob::simple_singleline(words.to_owned(), look::text(size, weight), color);
            job.wrap = TextWrapping::truncate_at_width(width.max(20.0));
            painter.layout_job(job)
        };
        let (white, dim) = (Color32::WHITE, Color32::from_rgb(0xd2, 0xd8, 0xe0));

        // Who it is comes first, and is never cut.
        let mut who = Vec::new();
        if let Some((name, about)) = &title.who {
            for (words, weight, color) in
                [(name, Weight::Semi, white), (about, Weight::Medium, dim)]
            {
                if !words.is_empty() {
                    let font = look::text(body, weight);
                    let mut job = LayoutJob::simple(words.clone(), font, color, whole.max(40.0));
                    job.halign = Align::Max;
                    who.push((painter.layout_job(job), color));
                }
            }
        }
        let widest = who.iter().map(|w| w.0.size().x).fold(0.0, f32::max);
        let mut top = inner.top();
        for (galley, color) in who {
            let height = galley.size().y;
            out.put(pos2(inner.right(), top), Align2::RIGHT_TOP, galley, color);
            top += height;
        }

        let series_first = title.series_first && !self.series.trim().is_empty();
        // When, at the other side, or below where both have no room.
        let mut left = inner.left();
        let mut room = whole;
        if !self.repeated {
            let day = if series_first {
                let large = large * 0.8;
                let wide = |words: &str| {
                    let galley = line(words, large, Weight::Bold, white, f32::INFINITY);
                    galley.size().x
                };
                // Beside the name, when at least half of the width is left there.
                let room = (whole - widest - 52.0).max(whole * 0.5).min(whole - 24.0);
                let series = without_middle(&self.series, room, wide);
                line(&series, large, Weight::Bold, white, whole - 24.0)
            } else {
                line(&title.title, large, Weight::Bold, white, whole - 24.0)
            };
            let dot = (large * 0.24).max(3.5);
            left += 2.0 * dot + large * 0.4;
            let beside = (widest + day.size().x + 48.0).max(title.other)
                <= whole.min(self.width - 2.0 * edge);
            if beside {
                top = inner.top();
                room -= widest + 24.0;
            }
            room -= left - inner.left();
            let height = day.size().y;
            let at = pos2(inner.left() + dot, top + height / 2.0);
            painter.circle_filled(at, dot + 1.0, Color32::BLACK);
            painter.circle_filled(at, dot, title.color);
            out.put(pos2(left, top), Align2::LEFT_TOP, day, white);
            top += height;
        }

        // Which image and its window, as low as in the other images of the row.
        let across = free.x_range().shrink(edge);
        let corner = if self.line > free.bottom() && self.line <= rect.bottom() {
            // Below the thumbnails too.
            rect.left() + edge.max(10.0) + 8.0
        } else {
            across.min
        };
        let low = Rect::from_min_max(
            pos2(corner, rect.top()),
            pos2(across.max, self.line.min(rect.bottom() - edge)),
        );
        let mut lines = Vec::new();
        // On every image too: nobody else says that a part of it is missing.
        lines.extend(
            self.covered
                .then(|| (COVERED_BY_FILE.to_owned(), Weight::Medium, dim)),
        );
        let input = AnnotationInput {
            header: self.header,
            viewport: self.viewport,
            identity: Identity::Hide,
        };
        let fields = [
            AnnotationField::Lossy,
            AnnotationField::Window,
            AnnotationField::Rotation,
            AnnotationField::Instance,
        ];
        // What is lost, and the number that reports quote, are told on every image.
        let each = [AnnotationField::Lossy, AnnotationField::Instance];
        let fields = fields.iter().filter(|f| !self.repeated || each.contains(f));
        for field in fields {
            let text = annotation_field(*field, &input);
            let all = match text {
                Some(window) if *field == AnnotationField::Window => self.about_window(window),
                text => [text, None, None],
            };
            lines.extend(all.into_iter().flatten().map(|w| (w, Weight::Medium, dim)));
            if *field == AnnotationField::Window {
                // One line, of what has room beside the scale.
                let mut words = slice_words(self.header, self.viewport);
                let wide = |words: &[String]| {
                    let font = look::text(body, Weight::Medium);
                    let galley = painter.layout_no_wrap(words.join(", "), font, dim);
                    galley.size().x
                };
                // Not as far as the letter of the side in the middle, which would go up for it.
                // Nor into a control beside it, such as the dock, or all would go above that.
                let end = low.right_bottom() - vec2(self.right, 0.0);
                let beside = self.obstacles.iter().chain(&self.taken);
                let beside = beside.filter(|r| {
                    r.y_range().contains(end.y - 1.0)
                        && r.right() + 100.0 < end.x
                        && !r.is_negative()
                });
                let beside = beside.map(|r| end.x - r.right() - 12.0);
                let most = beside.fold(whole / 2.0 - self.right - 40.0, f32::min);
                while !words.is_empty() && wide(&words) > most {
                    words.pop();
                }
                lines.extend((!words.is_empty()).then(|| (words.join(", "), Weight::Medium, dim)));
            }
        }
        let number = image_number(self.header, self.viewport);
        lines.push((number, Weight::Semi, white));
        lines.extend(self.phase.clone().map(|words| (words, Weight::Semi, white)));
        // A mammogram of the left breast has an "R" at one edge too, so this is on every image.
        let side = annotation_field(AnnotationField::Projection, &input);
        lines.extend(side.map(|words| (words, Weight::Semi, white)));
        let lines = lines.into_iter();
        let lines: Vec<_> = lines
            .map(|(words, weight, color)| (line(&words, body, weight, color, whole * 0.6), color))
            .collect();
        let size = vec2(
            lines.iter().map(|l| l.0.size().x).fold(0.0, f32::max),
            lines.iter().map(|l| l.0.size().y).sum(),
        );
        let at = low.right_bottom() - vec2(self.right, 0.0);
        let block = out.dodge(Align2::RIGHT_BOTTOM.anchor_size(at, size));
        let mut bottom = block.bottom();
        for (galley, color) in lines {
            let height = galley.size().y;
            let at = pos2(block.right(), bottom);
            out.put(at, Align2::RIGHT_BOTTOM, galley, color);
            bottom -= height;
        }
        if !self.repeated {
            self.scale(&mut out, low, view, body);
        }

        // The sides are always there, and make room where something else is already.
        let letters = header_edge_labels(self.header, view);
        let letter = if large > 20.0 { 19.0 } else { 14.0 };
        for (text, align, step) in [
            (letters.left, Align2::LEFT_CENTER, 1.0),
            (letters.right, Align2::RIGHT_CENTER, 1.0),
            (letters.bottom, Align2::CENTER_BOTTOM, -1.0),
            (letters.top, Align2::CENTER_TOP, 1.0),
        ] {
            if text.is_empty() {
                continue;
            }
            let galley = line(&text, letter, Weight::Semi, white, whole);
            let mut inner = inner;
            if align == Align2::CENTER_TOP {
                *inner.top_mut() = inner.top().min(self.above + edge);
            }
            if align == Align2::RIGHT_CENTER {
                // Beside the bar with the colours.
                *inner.right_mut() -= self.right;
            }
            let mut place = align.anchor_size(align.pos_in_rect(&inner), galley.size());
            if matches!(align, Align2::CENTER_BOTTOM | Align2::CENTER_TOP) {
                // Not so near to a text that it reads as its first word.
                place = place.expand2(vec2(14.0, 0.0));
            }
            let mut free = out.make_room(place, step, inner);
            if !out.is_free(free) {
                free = out.make_room(place, -step, inner);
            }
            out.put(align.pos_in_rect(&free), align, galley, white);
        }

        // The rest where nothing is.
        let mut more = Vec::new();
        if !self.repeated {
            let day = match title.title.as_str() {
                "Today" => format!("{}, ", title.day),
                _ => String::new(),
            };
            // The one of both that is not large.
            let small = match series_first {
                true => title.title.as_str(),
                false => self.series.as_str(),
            };
            let wide = |words: &str| {
                let galley = line(words, body, Weight::Medium, dim, f32::INFINITY);
                galley.size().x
            };
            let series = without_middle(small, room - wide(&day), wide);
            more.push(day + &series);
            let time = annotation_field(AnnotationField::ImageTime, &input);
            let day = self.header.file.study_date.as_deref().unwrap_or_default();
            more.extend(time.and_then(|time| without_day(&time, day)));
        }
        let first = more.len();
        more.extend(self.more.iter().map(|l| l.text.clone()));
        let last = more.len();
        more.extend(self.probe.clone().filter(|p| !p.trim().is_empty()));
        more.extend(self.pointed.clone());
        for (i, words) in more.into_iter().enumerate() {
            let mut galley = line(&words, body, Weight::Medium, dim, room);
            if (first..last).contains(&i) && galley.elided {
                // Over several lines, when there is room.
                let font = look::text(body, Weight::Medium);
                let whole = painter.layout(words, font, dim, room.max(20.0));
                let place = Rect::from_min_size(pos2(left, top), whole.size());
                if out.is_free(place) && place.bottom() < inner.bottom() {
                    galley = whole;
                }
            }
            let mut place = Rect::from_min_size(pos2(left, top), galley.size());
            if i == 0 && !self.repeated {
                // The name of the series tells what was computed, so it is not left out as long
                // as there is room below.
                place = out.make_room(place, 1.0, inner);
            }
            if out.is_free(place) && place.bottom() < inner.bottom() {
                top = place.bottom();
                out.put(place.min, Align2::LEFT_TOP, galley, dim);
            }
        }
        out.written
    }

    /// In a tile for which even the short texts are too much: whose image it is, its day and
    /// number, and the sides. Anything else only where it has room.
    fn tiny(&self, painter: &Painter, title: &Title, view: &ViewTransform) -> Vec<(String, Rect)> {
        const BODY: f32 = 9.5;
        let inner = self.free.shrink(5.0);
        let mut out = Out {
            painter,
            obstacles: &self.taken,
            written: Vec::new(),
        };
        let (white, dim) = (Color32::WHITE, Color32::from_rgb(0xd2, 0xd8, 0xe0));
        let line = |words: &str, size, color: Color32| {
            let font = look::text(size, Weight::Semi);
            let mut job = LayoutJob::simple(words.to_owned(), font, color, inner.width().max(40.0));
            job.halign = Align::Max;
            painter.layout_job(job)
        };
        let mut top = inner.top();
        let (name, about) = title.who.as_ref().map_or(("", ""), |w| (&w.0, &w.1));
        for (words, color) in [(name, white), (about, dim)] {
            if !words.is_empty() {
                let galley = line(words, BODY, color);
                let height = galley.size().y;
                out.put(pos2(inner.right(), top), Align2::RIGHT_TOP, galley, color);
                top += height;
            }
        }
        let input = AnnotationInput {
            header: self.header,
            viewport: self.viewport,
            identity: Identity::Hide,
        };
        let number = image_number(self.header, self.viewport);
        let at = inner.right_bottom() - vec2(self.right, 0.0);
        out.put(at, Align2::RIGHT_BOTTOM, line(&number, BODY, white), white);
        let covered = self.covered.then_some(COVERED_BY_FILE);
        for words in self.phase.as_deref().into_iter().chain(covered) {
            let galley = line(words, BODY, white);
            let place = Align2::RIGHT_BOTTOM.anchor_size(at, galley.size());
            let place = out.make_room(place, -1.0, inner);
            out.put(place.right_bottom(), Align2::RIGHT_BOTTOM, galley, white);
        }
        if !self.repeated {
            let day = line(&title.day, BODY, white);
            let at = pos2(inner.left() + 3.0, inner.bottom() - day.size().y / 2.0);
            painter.circle_filled(at, 4.0, Color32::BLACK);
            painter.circle_filled(at, 3.0, title.color);
            let at = inner.left_bottom() + vec2(9.0, 0.0);
            out.put(at, Align2::LEFT_BOTTOM, day, white);
        }
        let letters = header_edge_labels(self.header, view);
        let mut sides = inner;
        *sides.right_mut() -= self.right;
        for (text, align, step) in [
            (letters.bottom, Align2::CENTER_BOTTOM, -1.0),
            (letters.left, Align2::LEFT_CENTER, 1.0),
            (letters.right, Align2::RIGHT_CENTER, 1.0),
            (letters.top, Align2::CENTER_TOP, 1.0),
        ] {
            if !text.is_empty() {
                let galley = line(&text, 11.0, white);
                let place = align.anchor_size(align.pos_in_rect(&sides), galley.size());
                let place = out.make_room(place, step, inner);
                out.put(align.pos_in_rect(&place), align, galley, white);
            }
        }
        // The rest upwards from the corners, where nothing is.
        let window = [
            AnnotationField::Projection,
            AnnotationField::Instance,
            AnnotationField::Lossy,
            AnnotationField::Window,
        ];
        let window = window
            .into_iter()
            .filter(|f| !self.repeated || *f != AnnotationField::Window)
            .filter_map(|f| annotation_field(f, &input))
            .map(|w| (w, true));
        let more = self.more.iter().map(|l| (l.text.clone(), false));
        for (words, right) in window.chain(more) {
            let (corner, align) = if right {
                (sides.right_bottom(), Align2::RIGHT_BOTTOM)
            } else {
                (inner.left_bottom(), Align2::LEFT_BOTTOM)
            };
            let galley = line(&words, BODY, dim);
            let place = align.anchor_size(corner, galley.size());
            let place = out.make_room(place, -1.0, inner);
            if inner.contains_rect(place) && out.is_free(place) {
                out.put(align.pos_in_rect(&place), align, galley, dim);
            }
        }
        out.written
    }

    /// A line of a round length at the bottom left.
    fn scale(&self, out: &mut Out, low: Rect, view: &ViewTransform, size: f32) {
        let Some(spacing) = self.header.pixel_spacing else {
            return;
        };
        let room = f64::from((low.width() * 0.3).min(150.0)) * self.scale;
        let Some(bar) = scale_bar(spacing, view, room) else {
            return;
        };
        let length = (bar.pixels / self.scale) as f32;
        let label = crate::length::bar(&bar) + self.header.about_lengths();
        let color = Color32::WHITE;
        let font = look::text(size, Weight::Semi);
        let label = out.painter.layout_no_wrap(label, font, color);
        let space = vec2(length.max(label.size().x), label.size().y + 9.0);
        let usual = Align2::LEFT_BOTTOM.anchor_size(low.left_bottom(), space);
        let mut place = out.dodge(usual);
        if place.top() < low.top().max(self.free.top()) || !out.is_free(place) {
            // The small pictures leave nothing at the edge. Beside them, as low as possible.
            let steps = |over: f32| (0..(over / 8.0).max(0.0) as u16).map(|i| f32::from(i) * 8.0);
            let up = steps(low.height() / 2.0 - space.y);
            let across = low.width() / 2.0 - space.x;
            let mut places = up.flat_map(|y| steps(across).map(move |x| vec2(x, -y)));
            let free = places.find(|by| out.is_free(usual.translate(*by).expand(3.0)));
            match free {
                Some(by) => place = usual.translate(by),
                None => return,
            }
        }
        let y = place.top() + 5.0;
        let (a, b) = (pos2(place.left(), y), pos2(place.left() + length, y));
        for (width, color) in [(3.5, Color32::BLACK), (1.5, theme::ANNOTATION)] {
            let line = Stroke::new(width, color);
            out.painter.line_segment([a, b], line);
            for end in [a, b] {
                out.painter.line_segment([end, end - vec2(0.0, 6.0)], line);
            }
        }
        out.put(place.left_bottom(), Align2::LEFT_BOTTOM, label, color);
        if let Some((_, text)) = out.written.last_mut() {
            // Its line is as important as its length.
            *text = text.union(Rect::from_points(&[a - vec2(0.0, 6.0), b]));
        }
    }

    /// Below the middle of the image and at its left. Returns the text and the places.
    fn rulers(
        &self,
        out: &Out,
        rect: Rect,
        size: f32,
        raised: f32,
    ) -> (Option<(String, Rect)>, Vec<Rect>) {
        let painter = out.painter;
        let none = (None, Vec::new());
        let (Some(spacing), Some(view)) = (self.header.pixel_spacing, self.viewport.view()) else {
            return none;
        };
        // Ten centimetres, or less when they do not fit.
        let usual = 100.0 * view.zoom / spacing[0];
        let room = f64::from(rect.width()) * self.scale * 0.4;
        let Some(bar) = scale_bar(spacing, &view, room.min(usual)) else {
            return none;
        };
        let length = (bar.pixels / self.scale) as f32;
        let label = crate::length::bar(&bar) + self.header.about_lengths();
        // Above the letter of the side, and above the controls.
        let usual = pos2(rect.center().x, rect.bottom() - 28.0 - raised);
        let place = Rect::from_center_size(usual, vec2(length + 6.0, 12.0));
        let middle = out.make_room(place, -1.0, rect).center();
        let half = vec2(length / 2.0, 0.0);
        ruler(painter, middle - half, middle + half);
        let mut places = vec![Rect::from_center_size(middle, vec2(length + 6.0, 12.0))];
        // Beside the ruler, or above it when the side has no room.
        let width = painter
            .layout_no_wrap(label.clone(), font(size), theme::RULER)
            .size()
            .x;
        let (at, align) = if middle.x + half.x + 6.0 + width < rect.right() - 6.0 - self.right {
            (middle + half + vec2(6.0, 0.0), Align2::LEFT_CENTER)
        } else {
            (middle - vec2(0.0, 7.0), Align2::CENTER_BOTTOM)
        };
        let place = image_text(painter, at, align, &label, size, theme::RULER);
        places.push(place);
        // The corners need the rest of the height.
        if rect.height() > length + 12.0 * size {
            let middle = pos2(rect.left() + 32.0, rect.center().y);
            let half = vec2(0.0, length / 2.0);
            ruler(painter, middle - half, middle + half);
            places.push(Rect::from_center_size(middle, vec2(12.0, length + 6.0)));
        }
        (Some((label, place)), places)
    }
}

/// Text that goes out of the way.
struct Out<'a> {
    painter: &'a Painter,
    obstacles: &'a [Rect],
    written: Vec<(String, Rect)>,
}

impl Out<'_> {
    fn put(&mut self, at: Pos2, align: Align2, galley: Arc<Galley>, color: Color32) {
        let text = galley.text().to_owned();
        let place = outlined(self.painter, at, align, galley, color);
        self.written.push((text, place));
    }

    fn is_free(&self, place: Rect) -> bool {
        let apart = |r: &Rect| {
            let both = r.intersect(place);
            both.width() <= 0.0 || both.height() <= 0.0
        };
        self.obstacles
            .iter()
            .chain(self.written.iter().map(|w| &w.1))
            .all(apart)
    }

    /// Down or up in small steps, until nothing else is there. Stays where all is full.
    fn make_room(&self, place: Rect, step: f32, within: Rect) -> Rect {
        let mut next = place;
        while within.y_range().contains(next.center().y) {
            if self.is_free(next) {
                return next;
            }
            next = next.translate(vec2(0.0, 2.0 * step));
        }
        place
    }

    fn dodge(&self, place: Rect) -> Rect {
        aside(place, self.obstacles)
    }
}

/// Up, until nothing else is there. A little lower, when that is enough: between a wide bar and
/// the edge of the window a few points decide.
fn aside(mut place: Rect, obstacles: &[Rect]) -> Rect {
    let hit = |at: Rect| obstacles.iter().find(|o| o.intersects(at));
    if hit(place.expand(4.0)).is_none() {
        return place;
    }
    let lower = [0.0, 2.0, 4.0, 6.0, 8.0].map(|by| place.translate(vec2(0.0, by)));
    if let Some(lower) = lower.into_iter().find(|p| hit(p.expand(1.0)).is_none()) {
        return lower;
    }
    for _ in 0..8 {
        let Some(top) = hit(place.expand(4.0)).map(|o| o.top()) else {
            break;
        };
        place = place.translate(vec2(0.0, top - 6.0 - place.bottom()));
    }
    place
}

/// A line with eleven marks, the first, middle and last of them longer.
fn ruler(painter: &Painter, from: Pos2, to: Pos2) {
    let across = (to - from).normalized().rot90();
    for (width, color) in [(3.0, Color32::BLACK), (1.0, theme::RULER)] {
        let line = Stroke::new(width, color);
        painter.line_segment([from, to], line);
        for i in 0..=10_u8 {
            let at = from + (to - from) * (f32::from(i) / 10.0);
            let long = if i % 5 == 0 { 5.0 } else { 2.5 };
            painter.line_segment([at - across * long, at + across * long], line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{aside, without_middle};
    use eframe::egui::{Rect, pos2};

    #[test]
    fn a_block_goes_a_little_down_before_it_goes_far_up() {
        let at = |x: [f32; 2], y: [f32; 2]| Rect::from_min_max(pos2(x[0], y[0]), pos2(x[1], y[1]));
        let bar = at([60.0, 940.0], [480.0, 556.0]);
        let block = at([820.0, 986.0], [554.0, 622.0]);
        assert_eq!(aside(block, &[]), block);
        let moved = aside(block, &[bar]);
        assert!(moved.top() > bar.bottom() && moved.top() < bar.bottom() + 4.0);
        // Not when that is in the way in earnest.
        let dock = at([200.0, 900.0], [570.0, 630.0]);
        assert_eq!(aside(block, &[bar, dock]).bottom(), bar.top() - 6.0);
    }

    #[test]
    fn a_long_description_loses_its_middle() {
        let measure = |t: &str| t.chars().count() as f32;
        let words = "Thorax with contrast, portal venous phase, 1 mm";
        assert_eq!(without_middle(words, 60.0, measure), words);
        let short = without_middle(words, 21.0, measure);
        assert_eq!(short, "Thorax wit\u{2026}hase, 1 mm");
        assert_eq!(without_middle(words, 1.0, measure), "\u{2026}");
        // Letters of more than one byte.
        assert_eq!(
            without_middle("\u{e4}\u{f6}\u{fc}\u{e4}\u{f6}", 3.0, measure),
            "\u{e4}\u{2026}\u{f6}"
        );
    }
}
