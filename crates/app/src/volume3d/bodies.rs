//! ROIs over several images as bodies in the volume, with their volumes, like "ROI Volumes" of
//! Horos. A volume is worked out from the outlines, never from the picture.
//!
//! The ROIs are those of the open study, also when they are not saved yet, and otherwise those
//! that were saved last. Everything that reads files or makes a body is done on a thread.

use super::draw::image_text;
use super::gpu::{Gfx, SentBodies, Within};
use super::scene::{Mode, Scene};
use super::ui::{heading, small};
use crate::roi::solid::{Drawn, MOST_LISTED, Planes, Solid, Version, shape, solids};
use crate::roi::{Drawing, Rois};
use crate::theme;
use eframe::egui::{
    self, Align2, AtomExt as _, Button, Color32, Painter, Rect, RichText, ScrollArea, Slider, Ui,
    pos2, vec2,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_library::Library;
use viewer_render::{MOST_BODIES, Paint};

/// How a body is seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub name: String,
    pub color: [f32; 3],
    pub opacity: f32,
}

/// On the graphics device.
#[derive(Clone)]
struct OnGpu {
    sent: SentBodies,
    /// In their order.
    names: Vec<String>,
}

static NUMBERS: AtomicU64 = AtomicU64::new(1);

/// What the ROIs of a series are, and the shape of those that were asked for.
struct Made {
    planes: Arc<Planes>,
    /// Only when the ROIs are others than before.
    list: Option<(Version, Vec<Solid>)>,
    shape: Option<OnGpu>,
}

struct Job {
    stop: Arc<AtomicBool>,
    result: Receiver<Result<Option<Made>, String>>,
    of: (Option<Version>, Vec<String>),
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub struct Bodies {
    /// Somebody has asked for them. Before that nothing is read.
    pub wanted: bool,
    /// Those of the open study, when they are others than before.
    drawn: Option<Drawn>,
    planes: Option<Arc<Planes>>,
    list: Option<(Version, Vec<Solid>)>,
    pub seen: Vec<Seen>,
    /// To be shown as soon as it is known: one of a name, or the first ones.
    pub first: Option<Option<String>>,
    pub chosen: Option<String>,
    on_gpu: Option<OnGpu>,
    job: Option<Job>,
    /// What was tried last, so that an error is not tried again and again.
    tried: Option<(Option<Version>, Vec<String>)>,
    pub error: Option<String>,
    /// Without the volume around them.
    pub alone: bool,
}

impl Bodies {
    /// The ROIs of the open study, or `None` when it is not open.
    pub fn look_at(&mut self, rois: Option<&Rois>) {
        let Some(rois) = rois else {
            return;
        };
        let version = rois.version();
        let known = self.drawn.as_ref().map(|d| d.version);
        if version.is_some() && version != known {
            self.drawn = rois.drawn();
        }
    }

    pub fn list(&self) -> &[Solid] {
        self.list.as_ref().map_or(&[], |l| &l.1)
    }

    fn names(&self) -> Vec<String> {
        self.seen.iter().map(|s| s.name.clone()).collect()
    }

    /// In the picture or on its way there.
    pub fn is_seen(&self, name: &str) -> bool {
        self.seen.iter().any(|s| s.name == name)
    }

    /// `false` when there are as many as a picture can have.
    pub fn show(&mut self, name: &str, on: bool) -> bool {
        self.first = None;
        self.seen.retain(|s| s.name != name);
        if !on {
            return true;
        }
        let Some(solid) = self.list().iter().find(|s| s.name == name && s.is_solid()) else {
            return true;
        };
        let color = solid.color;
        if self.seen.len() == MOST_BODIES {
            return false;
        }
        self.seen.push(Seen {
            name: name.to_owned(),
            color,
            opacity: 1.0,
        });
        true
    }

    /// In place of the oldest one, when there are as many as a picture can have.
    fn show_also(&mut self, name: String) {
        if !self.is_seen(&name) && !self.show(&name, true) {
            self.seen.remove(0);
            self.show(&name, true);
        }
        self.chosen = Some(name);
    }

    /// Those that are on the graphics device, with their colours as they are now.
    fn painted(&self) -> Option<(SentBodies, [Paint; MOST_BODIES])> {
        let on_gpu = self.on_gpu.as_ref().filter(|_| !self.seen.is_empty())?;
        let mut paints = [Paint::default(); MOST_BODIES];
        for (paint, name) in paints.iter_mut().zip(&on_gpu.names) {
            if let Some(seen) = self.seen.iter().find(|s| s.name == *name) {
                *paint = Paint {
                    color: seen.color,
                    opacity: seen.opacity,
                };
            }
        }
        Some((on_gpu.sent.clone(), paints))
    }

    /// Everything that was asked for is there, or says why it is not.
    pub fn is_settled(&self) -> bool {
        self.job.is_none() && (!self.wanted || self.tried == Some(self.target()))
    }

    fn target(&self) -> (Option<Version>, Vec<String>) {
        let version = match &self.drawn {
            Some(drawn) => Some(drawn.version),
            None => Some(Version::Saved),
        };
        (version, self.names())
    }

    fn take(&mut self, made: Made) {
        self.planes = Some(made.planes);
        if let Some(list) = made.list {
            self.list = Some(list);
            // What has no body any more is not in the picture.
            let solid: Vec<String> = self
                .list()
                .iter()
                .filter(|s| s.is_solid())
                .map(|s| s.name.clone())
                .collect();
            self.seen.retain(|s| solid.contains(&s.name));
            match self.first.take() {
                // Those of the open study can come after those that are saved.
                Some(Some(name)) if !solid.contains(&name) => self.first = Some(Some(name)),
                Some(Some(name)) => self.show_also(name),
                Some(None) => {
                    for name in solid.iter().take(MOST_BODIES) {
                        self.show(name, true);
                    }
                    self.chosen = solid.first().cloned();
                }
                None => {}
            }
        }
        self.on_gpu = made.shape;
    }
}

impl Scene {
    /// Opens the panel, with the bodies of the first names, or of this one.
    pub fn show_bodies(&mut self, name: Option<String>) {
        self.panel = Some(super::scene::Panel::Bodies);
        self.mode = Mode::Volume;
        // The panel says why.
        if self.phases.is_some() {
            return;
        }
        let bodies = &mut self.bodies;
        bodies.wanted = true;
        let is_solid = |name: &String| {
            let mut all = bodies.list().iter();
            all.any(|s| s.name == *name && s.is_solid())
        };
        match name {
            Some(name) if is_solid(&name) => bodies.show_also(name),
            None if bodies.list.is_some() => {}
            name => bodies.first = Some(name),
        }
    }

    /// Before each frame.
    pub fn bodies_logic(&mut self, gfx: Option<&Arc<Gfx>>, library: &Library) {
        if !self.bodies.wanted {
            return;
        }
        if let Some(job) = &self.bodies.job {
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("It failed unexpectedly.".into()),
            };
            let of = job.of.clone();
            self.bodies.job = None;
            self.bodies.tried = Some(of);
            match result {
                Ok(Some(made)) => {
                    self.bodies.error = None;
                    self.bodies.take(made);
                }
                Ok(None) => {}
                Err(why) => {
                    self.bodies.error = Some(why);
                    self.bodies.on_gpu = None;
                }
            }
        }
        let target = self.bodies.target();
        if self.bodies.tried.as_ref() == Some(&target) {
            return;
        }
        let Some((study, series)) = self.ids else {
            self.bodies.error = Some("These images do not say to which study they belong.".into());
            self.bodies.tried = Some(target);
            return;
        };
        // The device may come later.
        if gfx.is_none() && self.on_gpu.is_some() {
            return;
        }
        let stop = Arc::<AtomicBool>::default();
        let (sender, result) = channel();
        let (ours, wake) = (Arc::clone(&stop), Arc::clone(&self.wake));
        let (library, gfx) = (library.clone(), gfx.cloned());
        let (drawn, planes) = (self.bodies.drawn.clone(), self.bodies.planes.clone());
        let known = self.bodies.list.clone().filter(|l| Some(l.0) == target.0);
        let names = target.1.clone();
        // Without a thread the sender is dropped, which is an answer too.
        let _ = std::thread::Builder::new()
            .name("3d-bodies".into())
            .spawn(move || {
                let stop = || ours.load(Ordering::Relaxed);
                let work = || {
                    let planes = match planes {
                        Some(planes) => planes,
                        None => match Planes::read(&library, study, series, &stop)? {
                            Some(planes) => Arc::new(planes),
                            None => return Ok(None),
                        },
                    };
                    let (list, new) = match known {
                        Some(known) => (known, false),
                        None => {
                            let drawn = match drawn {
                                Some(drawn) => drawn,
                                None => Drawn::saved(&library, study)?,
                            };
                            ((drawn.version, solids(&drawn, &planes)), true)
                        }
                    };
                    let some: Vec<Solid> = names
                        .iter()
                        .filter_map(|n| list.1.iter().find(|s| s.name == *n && s.is_solid()))
                        .cloned()
                        .collect();
                    let mut on_gpu = None;
                    if let (false, Some(gfx)) = (some.is_empty(), gfx) {
                        let Some(made) = shape(&some, &planes, &stop)? else {
                            return Ok(None);
                        };
                        let bodies = viewer_render::Bodies::upload(
                            &gfx.device,
                            &gfx.queue,
                            made.dims,
                            made.origin,
                            made.steps,
                            &made.depth,
                        );
                        on_gpu = Some(OnGpu {
                            sent: SentBodies {
                                bodies: bodies.map_err(|e| format!("No body: {e}."))?,
                                shape: Arc::new(made),
                                number: NUMBERS.fetch_add(1, Ordering::Relaxed),
                            },
                            names: some.into_iter().map(|s| s.name).collect(),
                        });
                    }
                    Ok(Some(Made {
                        planes,
                        list: new.then_some(list),
                        shape: on_gpu,
                    }))
                };
                let result = catch_unwind(AssertUnwindSafe(work));
                let result = result.unwrap_or_else(|_| Err("It failed unexpectedly.".into()));
                let _ = sender.send(result);
                wake();
            });
        self.bodies.job = Some(Job {
            stop,
            result,
            of: target,
        });
    }

    /// Whether bodies can be in the picture at all, and otherwise why not.
    pub fn no_bodies(&self) -> Option<&'static str> {
        if self.bodies.seen.is_empty() {
            None
        } else if self.mode != Mode::Volume {
            Some("ROI volumes are seen in volume rendering only")
        } else if self.over.is_some() {
            Some("ROI volumes are not seen with another series on top")
        } else {
            None
        }
    }

    /// What a picture has of them.
    pub(super) fn within(&self) -> Option<Within> {
        if self.mode != Mode::Volume || self.over.is_some() {
            return None;
        }
        let surfaces = self.surfaces();
        let (sent, paints) = self.bodies.painted().unzip();
        if sent.is_none() && surfaces.iter().all(Option::is_none) {
            return None;
        }
        Some(Within {
            sent,
            paints: paints.unwrap_or_default(),
            surfaces,
            light: self.curve.light.shading(),
            alone: self.bodies.alone,
        })
    }

    /// There are some, but the picture on the screen has none yet.
    pub(super) fn solids_are_missing(&self) -> bool {
        let Some((within, shown)) = self.within().zip(self.picture.shown()) else {
            return false;
        };
        let there = shown.wanted.within.as_ref();
        there.is_none_or(|t| within.sent.is_some() && t.sent.is_none())
    }

    /// Those of the picture on the screen: colour, name and volume.
    fn legend(&self, names: bool) -> Vec<(Color32, String)> {
        let shown = self.picture.shown();
        let there =
            shown.is_none_or(|s| s.wanted.within.as_ref().is_some_and(|w| w.sent.is_some()));
        if !there || self.no_bodies().is_some() {
            return Vec::new();
        }
        let list = self.bodies.list();
        let seen = self.bodies.seen.iter().enumerate();
        seen.filter_map(|(i, s)| {
            let solid = list.iter().find(|l| l.name == s.name)?;
            // Names that somebody has typed can be those of persons.
            let name = match names && !s.name.is_empty() {
                true => s.name.clone(),
                false => format!("ROI {}", i + 1),
            };
            Some((color(s.color), format!("{name}  {}", solid.value())))
        })
        .collect()
    }

    /// Below the other texts at the left, a line each. They stay together.
    pub fn paint_legend(&self, painter: &Painter, rect: Rect, names: bool, taken: &mut Vec<Rect>) {
        const SIZE: f32 = 12.0;
        let mut lines = self.legend(names);
        lines.extend(self.surface_lines());
        let size = |text: &String| {
            let galley = painter.layout_no_wrap(text.clone(), theme::font(SIZE), theme::ANNOTATION);
            galley.size() + vec2(18.0, 2.0)
        };
        let sizes: Vec<egui::Vec2> = lines.iter().map(|l| size(&l.1)).collect();
        let Some(step) = sizes.iter().map(|s| s.y).reduce(f32::max) else {
            return;
        };
        let wide = sizes.iter().map(|s| s.x).fold(0.0, f32::max);
        let corner = rect.left_top() + vec2(6.0, 6.0);
        let block = Rect::from_min_size(corner, vec2(wide, step * lines.len() as f32));
        let block = crate::toolbar::floating::settle(block, rect, false, taken);
        taken.push(block);
        for (i, (color, text)) in lines.iter().enumerate() {
            let y = block.top() + step * (i as f32 + 0.5);
            let dot = Rect::from_center_size(pos2(block.left() + 6.0, y), egui::Vec2::splat(9.0));
            painter.rect_filled(dot.expand(1.0), 2.0, Color32::from_black_alpha(200));
            painter.rect_filled(dot, 2.0, *color);
            let at = pos2(block.left() + 16.0, y);
            image_text(
                painter,
                at,
                Align2::LEFT_CENTER,
                text,
                SIZE,
                theme::ANNOTATION,
            );
        }
    }

    /// The same for a page that writes the text itself, beside each of them in the picture.
    pub(super) fn bodies_on_picture(&self) -> Vec<Drawing> {
        let Some(planes) = &self.bodies.planes else {
            return Vec::new();
        };
        let (camera, size) = (self.seen(), self.seen_size());
        let (list, legend) = (self.bodies.list(), self.legend(false));
        let seen = self.bodies.seen.iter();
        let seen = seen.filter_map(|s| list.iter().find(|l| l.name == s.name));
        // The legend has one line for each of these, or none at all.
        let drawing = |((color, _), (i, solid)): (&(Color32, String), (usize, &Solid))| {
            let corners = solid.corners(planes).into_iter();
            let around = corners.map(|p| camera.pixel_of(size, p).ok()?);
            Drawing::about_body(
                around.flatten().collect(),
                &solid.name,
                format!("ROI {}", i + 1),
                solid.value(),
                [color.r(), color.g(), color.b()],
            )
        };
        legend.iter().zip(seen.enumerate()).map(drawing).collect()
    }

    /// For screen readers and for the description of a file: nothing that somebody typed.
    pub fn bodies_text(&self) -> Option<String> {
        let all: Vec<String> = self.legend(false).into_iter().map(|l| l.1).collect();
        (!all.is_empty()).then(|| {
            format!(
                "ROI volumes, from the areas of the outlines and the distances between their \
                 images: {}.",
                all.join(", ")
            )
        })
    }
}

fn color(c: [f32; 3]) -> Color32 {
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

pub fn panel(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "ROI Volumes");
    if scene.phases.is_some() {
        warn(
            ui,
            "ROIs belong to the images of one phase. Open that phase by itself.",
        );
        return;
    }
    scene.bodies.wanted = true;
    if scene.bodies.list.is_none() && scene.bodies.first.is_none() {
        scene.bodies.first = Some(None);
    }
    if let Some(why) = scene.no_bodies() {
        warn(ui, &format!("{why}."));
    }
    if let Some(error) = &scene.bodies.error {
        warn(ui, error);
    }
    if scene.bodies.list.is_none() {
        if scene.bodies.error.is_none() {
            small(ui, "Reading the ROIs of this series.");
        }
        return;
    }
    if scene.bodies.list().is_empty() {
        small(
            ui,
            "No ROI of this series has an area. Draw one with the same name on several images.",
        );
        return;
    }
    let list = scene.bodies.list().to_vec();
    if list.len() == MOST_LISTED {
        small(ui, &format!("The first {MOST_LISTED} names."));
    }
    let height = theme::ROW;
    ScrollArea::vertical()
        .id_salt("bodies3d")
        .max_height(200.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, list.len(), |ui, rows| {
            let wide = vec2(ui.available_width() - height - 24.0, height);
            for solid in &list[rows] {
                ui.horizontal(|ui| row(ui, scene, solid, wide));
            }
        });
    ui.checkbox(&mut scene.bodies.alone, "Without the volume around them")
        .on_hover_text("Only the ROI volumes are in the picture");
    let chosen = scene.bodies.chosen.clone();
    let chosen = chosen.and_then(|c| list.iter().find(|s| s.name == c));
    if let Some(solid) = chosen {
        ui.separator();
        about(ui, scene, solid);
    }
    ui.add_space(6.0);
    small(
        ui,
        "The picture is made of voxels and is no measurement. The volume is worked out from the \
         outlines.",
    );
}

fn title(name: &str) -> &str {
    match name {
        "" => "ROIs without a name",
        name => name,
    }
}

fn row(ui: &mut Ui, scene: &mut Scene, solid: &Solid, wide: egui::Vec2) {
    let name = title(&solid.name);
    let mut on = scene.bodies.is_seen(&solid.name);
    let hint = match solid.is_solid() {
        true => format!("Show {name} in the picture"),
        false => solid.lines().join(" "),
    };
    let full = !on && scene.bodies.seen.len() == MOST_BODIES;
    let enabled = solid.is_solid() && !full;
    let toggle = ui.add_enabled(enabled, egui::Checkbox::without_text(&mut on));
    toggle.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, &hint));
    let toggle = toggle.on_hover_text(&hint);
    let most = format!("There are {MOST_BODIES} in the picture. Take one of them away first.");
    let toggle = toggle.on_disabled_hover_text(if full { &most } else { &hint });
    if toggle.changed() {
        scene.bodies.show(&solid.name, on);
        scene.bodies.chosen = Some(solid.name.clone());
        if on {
            scene.mode = Mode::Volume;
        }
    }
    let is = scene.bodies.chosen.as_ref() == Some(&solid.name);
    let dim = if solid.is_solid() {
        theme::TEXT
    } else {
        theme::DIM
    };
    // A long name is cut, but never a number.
    let name = RichText::new(name).color(dim).atom_shrink(true);
    let value = RichText::new(solid.value()).color(dim);
    let button = Button::selectable(is, (name, egui::Atom::grow(), value));
    if ui.add_sized(wide, button).clicked() {
        scene.bodies.chosen = Some(solid.name.clone());
    }
}

fn about(ui: &mut Ui, scene: &mut Scene, solid: &Solid) {
    ui.add(egui::Label::new(RichText::new(title(&solid.name)).strong()).truncate());
    if let Some(seen) = scene.bodies.seen.iter_mut().find(|s| s.name == solid.name) {
        ui.horizontal(|ui| {
            ui.label("Color");
            super::appearance::color_button(ui, &mut seen.color)
                .on_hover_text("Of the body only. The ROIs keep theirs");
        });
        ui.horizontal(|ui| {
            ui.label("Opacity");
            let mut percent = seen.opacity * 100.0;
            ui.spacing_mut().slider_width = 84.0;
            let slider = Slider::new(&mut percent, 5.0..=100.0);
            if ui.add(slider.fixed_decimals(0).suffix(" %")).changed() {
                seen.opacity = percent / 100.0;
            }
        });
    }
    for (i, line) in solid.lines().iter().enumerate() {
        match i {
            0 => _ = ui.add(egui::Label::new(line).wrap()),
            _ => small(ui, line),
        }
    }
}

fn warn(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).size(theme::SMALL).color(theme::WARN);
    ui.add(egui::Label::new(text).wrap());
}
