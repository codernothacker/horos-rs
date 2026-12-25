//! One plug-in at work: its parameters, a preview on the image that is shown, the run and what
//! came of it.

use super::save::Writer;
use super::work::{self, Drawn, Of, Order, Scope};
use super::{Answer, Item, Place};
use crate::feature::{FeatureContext, Request};
use crate::look::widgets::{self, plain};
use crate::look::{self, DIM, Glyph, INK, SMALL, Size, WARN, Weight};
use crate::pacs::widgets::{button, main_button, page, page_look, part};
use crate::tasks::{Post, Services};
use crate::viewer::{Preview, StudyView, Subject, floating_style, places_taken, take_place};
use crate::{roi, theme, toolbar};
use eframe::egui::{
    self, Align, Area, ComboBox, FontId, Frame, Id, Layout, Margin, Order as Layer, Rect, RichText,
    ScrollArea, Sense, Slider, TextEdit, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use viewer_engine::LoadedFrame;
use viewer_library::{Library, SeriesId, StudyId};
use viewer_plugin::{
    Control, Ended, Gives, Manifest, Module, Output, Package, Parameter, ParameterKind, Table,
    Value, Values, WorksOn,
};
use viewer_roi::Roi;

/// Inside of the floating card.
const WIDTH: f32 = 268.0;
/// More than the texts at the bottom of an image need.
const LOW: f32 = 100.0;
/// Between the card and what is below it: the letter of the side of the body goes there.
const LETTER: f32 = 34.0;
/// The preview waits until the user stops moving something.
const REST: Duration = Duration::from_millis(250);

/// What work on another thread has to say.
pub enum Step {
    Scope(Result<Arc<Scope>, String>),
    Preview(Result<Option<LoadedFrame>, Ended>),
    Done(Result<Finished, Failure>),
    TableSaved(Result<(), String>),
}

pub struct Finished {
    output: Output,
    rois: Vec<(roi::Place, Roi)>,
    /// The new one, and how many images it has.
    series: Option<(SeriesId, usize)>,
    note: Option<String>,
}

pub enum Failure {
    Plugin(Ended),
    /// The library did not take all, and so many images are there.
    Library(String, usize),
}

/// What is left to be seen of a run.
#[derive(Default)]
struct Shown {
    message: Option<String>,
    table: Option<Table>,
    /// Of its columns, when it was drawn once.
    widths: Option<Vec<f32>>,
    rois: usize,
    series: Option<(SeriesId, usize)>,
    /// What people have set about the images that it was computed from.
    note: Option<String>,
}

pub struct Panel {
    place: Place,
    /// Changes with each panel and run.
    run: u64,
    hash: String,
    manifest: Arc<Manifest>,
    module: Module,
    patient: bool,
    study: StudyId,
    values: Values,
    /// When something was changed, for the preview.
    changed: Instant,

    subject: Option<Subject>,
    free: Option<Rect>,
    /// Texts on the images, which the card does not cover by itself.
    texts: Vec<Rect>,
    /// What `scope` is about. `None` when it has to be read again.
    about: Option<Of>,
    /// Of what is set by hand about images, when `scope` was read.
    revision: u64,
    reading: Option<(Arc<Control>, Arc<AtomicUsize>)>,
    scope: Option<Result<Arc<Scope>, String>>,

    wants_preview: bool,
    previewing: Option<Arc<Control>>,
    /// What the last preview was made of, also when it failed.
    previewed: Option<(Arc<LoadedFrame>, Values)>,
    preview_error: Option<String>,
    /// Made, and not yet given to the view.
    preview: Option<LoadedFrame>,

    wants_run: bool,
    running: Option<Arc<Control>>,
    new_rois: Vec<(roi::Place, Roi)>,
    shown: Option<Result<Shown, String>>,

    pub wants_file: Option<String>,
    pub table_said: Option<Result<(), String>>,
    /// Where the user has moved the card, from its usual place.
    moved: Vec2,
    dragged: bool,
    card: Option<Rect>,
    /// Height of the buttons below its list.
    foot: f32,
    /// Height of the texts below it.
    low: f32,
    /// Its usual place below the upper edge of what is free.
    top: f32,
    /// Where it began in the last frames.
    tops: [f32; 4],
    ended: bool,
}

impl Panel {
    pub(super) fn new(
        place: Place,
        run: u64,
        item: &Item,
        package: &Package,
        study: StudyId,
        values: Values,
    ) -> Self {
        Self {
            place,
            // Room for the runs of this panel.
            run: run << 20,
            hash: item.entry.hash.clone(),
            manifest: Arc::new(package.manifest.clone()),
            module: package.module.clone(),
            patient: item.entry.patient,
            study,
            values,
            changed: Instant::now(),
            subject: None,
            free: None,
            texts: Vec::new(),
            about: None,
            revision: 0,
            reading: None,
            scope: None,
            wants_preview: true,
            previewing: None,
            previewed: None,
            preview_error: None,
            preview: None,
            wants_run: false,
            running: None,
            new_rois: Vec::new(),
            shown: None,
            wants_file: None,
            table_said: None,
            moved: Vec2::ZERO,
            dragged: false,
            card: None,
            foot: 40.0,
            low: LOW,
            top: 0.0,
            tops: [f32::MAX; 4],
            ended: false,
        }
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn title(&self) -> String {
        self.manifest.title()
    }

    /// As a control does.
    pub fn set(&mut self, id: &str, value: Value) {
        self.values.insert(id.to_owned(), value);
        self.values = self.manifest.settle(&self.values);
        self.changed = Instant::now();
    }

    pub fn values(&self) -> &Values {
        &self.values
    }

    pub(super) fn place(&self) -> Place {
        self.place
    }

    pub fn run_number(&self) -> u64 {
        self.run
    }

    /// Whether an answer is for this panel. A preview or a run that was given up has ended by
    /// itself, and what it says is not lost but harmless.
    pub fn waits_for(&self, run: u64) -> bool {
        run >> 20 == self.run >> 20
    }

    /// It goes away before the next frame.
    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn has_ended(&self) -> bool {
        self.ended
    }

    /// Ends all work.
    pub fn stop(&mut self) -> u64 {
        let reading = self.reading.as_ref().map(|r| &r.0);
        let all = reading
            .into_iter()
            .chain(&self.previewing)
            .chain(&self.running);
        all.for_each(|c| c.stop());
        self.run >> 20
    }

    fn gives_images(&self) -> bool {
        self.manifest.gives(Gives::Images)
    }

    /// A preview can be made of what is on the screen.
    fn can_preview(&self) -> bool {
        self.gives_images() && self.subject.as_ref().is_some_and(|s| !s.slab)
    }

    pub fn settled(&self) -> bool {
        let made = |s: &Subject| {
            let frame = s.frame.as_ref();
            let now = |p: &(Arc<LoadedFrame>, Values)| {
                frame.is_some_and(|f| Arc::ptr_eq(&p.0, f)) && p.1 == self.values
            };
            self.previewed.as_ref().is_some_and(now)
        };
        let waits = self.wants_preview
            && self.can_preview()
            && !matches!(self.scope, Some(Err(_)))
            && !self.subject.as_ref().is_some_and(made);
        self.scope.is_some()
            && !waits
            && !self.wants_run
            && self.running.is_none()
            && self.previewing.is_none()
            && self.preview.is_none()
            && self.new_rois.is_empty()
    }

    /// Without what a plug-in says, because that could have been made from an image.
    pub fn state(&self) -> String {
        let run = match (&self.running, &self.shown) {
            (Some(_), _) => "running",
            (_, Some(Ok(_))) => "done",
            (_, Some(Err(_))) => "failed",
            _ => "waits",
        };
        let preview = match (&self.preview_error, &self.previewed) {
            (Some(_), _) => "failed",
            (_, Some(_)) => "made",
            _ => "none",
        };
        format!("{} {run}, preview {preview}", self.title())
    }

    /// Why the last run failed.
    pub fn error(&self) -> Option<&str> {
        self.shown.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub fn table(&self) -> Option<&Table> {
        self.shown.as_ref()?.as_ref().ok()?.table.as_ref()
    }

    /// What stands beside the result about sizes and values set by hand.
    pub fn note(&self) -> Option<&str> {
        self.shown.as_ref()?.as_ref().ok()?.note.as_deref()
    }

    pub fn new_series(&self) -> Option<SeriesId> {
        let shown = self.shown.as_ref()?.as_ref().ok()?;
        shown.series.map(|s| s.0)
    }

    #[cfg(test)]
    pub fn message(&self) -> Option<&str> {
        self.shown.as_ref()?.as_ref().ok()?.message.as_deref()
    }

    /// The images have to be read again.
    #[cfg(test)]
    pub fn is_stale(&self) -> bool {
        self.about.is_none()
    }

    #[cfg(test)]
    pub fn running(&self) -> Option<&Arc<Control>> {
        self.running.as_ref()
    }

    /// Where the card is.
    pub fn card(&self) -> Option<Rect> {
        self.card
    }

    /// These studies have other images now, or are merged with other ones.
    pub fn images_changed(&mut self, studies: &[StudyId], library: &Library) {
        let shown = library.shown_in(self.study);
        let is_it = |s: &StudyId| *s == self.study || library.shown_in(*s) == shown;
        if studies.iter().any(is_it) {
            self.about = None;
        }
    }

    /// The images of what the plug-in works on, once.
    fn read(&mut self, of: Of, services: Services, post: &Post<Answer>) {
        let revision = roi::revision(services.library.root());
        let known = self.about == Some(of) && self.revision == revision;
        if known || self.running.is_some() {
            return;
        }
        if let Some((control, _)) = self.reading.take() {
            control.stop();
        }
        if let Some(control) = self.previewing.take() {
            control.stop();
        }
        (self.scope, self.previewed) = (None, None);
        (self.about, self.revision) = (Some(of), revision);
        self.run += 1;
        let (control, done) = (Arc::new(Control::default()), Arc::new(AtomicUsize::new(0)));
        self.reading = Some((Arc::clone(&control), Arc::clone(&done)));
        let (place, run, post) = (self.place, self.run, post.clone());
        let (library, study) = (services.library.clone(), self.study);
        let started = services.tasks.detached("plugin-images", move |_| {
            let scope = work::scope(&library, study, of, &control, &done);
            // Another one is being read already.
            if !control.cancel.load(Ordering::Relaxed) {
                post.send(Answer::Panel(
                    place,
                    run,
                    Box::new(Step::Scope(scope.map(Arc::new))),
                ));
            }
        });
        if let Err(e) = started {
            (self.reading, self.scope) = (None, Some(Err(e)));
        }
    }

    /// Before each frame, for the panel over the images of a window.
    pub(super) fn follow(&mut self, view: &mut StudyView, services: Services, post: &Post<Answer>) {
        self.free = view.free_place();
        self.texts = view.text_places();
        self.subject = view.subject();
        if let Some(subject) = &self.subject {
            let row = &subject.series;
            let of = match self.manifest.works_on {
                _ if row.id.0 < 0 => Of::Marked,
                // Studies that are merged can be of different patients.
                WorksOn::Study => {
                    Of::Study(row.merged_from.as_ref().map_or(self.study, |m| m.study.id))
                }
                _ => Of::Series(row.id),
            };
            self.read(of, services, post);
        }
        self.follow_preview(view, services, post);
        if !self.new_rois.is_empty() {
            let rois = std::mem::take(&mut self.new_rois);
            let number = rois.len();
            let front = match &self.subject {
                Some(subject) => subject.place.clone(),
                None => rois[0].0.clone(),
            };
            match (
                view.rois_mut().add_from_plugin(rois, &front),
                &mut self.shown,
            ) {
                (Ok(()), Some(Ok(shown))) => shown.rois = number,
                (Ok(()), _) => {}
                (Err(e), _) => self.shown = Some(Err(format!("The ROIs were not added: {e}"))),
            }
        }
        // Something may have changed since the click, and then it is read first.
        if self.scope.is_some()
            && std::mem::take(&mut self.wants_run)
            && let Some(subject) = &self.subject
        {
            let front = subject.place.clone();
            let window = subject.window;
            let rois = view.rois().for_plugins();
            self.start(Some(front), window, rois, services, post);
        }
    }

    /// The same for a tab, which has no images.
    pub(super) fn follow_study(&mut self, services: Services, post: &Post<Answer>) {
        self.read(Of::Study(self.study), services, post);
        if self.scope.is_some() && std::mem::take(&mut self.wants_run) {
            self.start(None, None, Vec::new(), services, post);
        }
    }

    fn follow_preview(&mut self, view: &mut StudyView, services: Services, post: &Post<Answer>) {
        let frame = self.subject.as_ref().and_then(|s| s.frame.clone());
        let is_now = |p: &(Arc<LoadedFrame>, Values)| {
            frame.as_ref().is_some_and(|f| Arc::ptr_eq(&p.0, f)) && p.1 == self.values
        };
        let made = self.previewed.as_ref().is_some_and(is_now);
        if let Some(image) = self.preview.take()
            && let Some((of, _)) = self.previewed.as_ref().filter(|_| made)
        {
            view.set_preview(Some(Preview {
                of: Arc::clone(of),
                made: Arc::new(image),
                text: format!("PREVIEW: {}, not saved", self.title()),
            }));
        }
        let wanted = self.wants_preview && self.can_preview() && self.running.is_none();
        // The one of the values before stays until there is a new one, and while an image is
        // being read, but not on another image.
        let same_image = self
            .previewed
            .as_ref()
            .is_some_and(|p| frame.as_ref().is_none_or(|f| Arc::ptr_eq(&p.0, f)));
        if view.has_preview() && (!wanted || self.preview_error.is_some() || !same_image) {
            view.set_preview(None);
        }
        view.keep_preview();
        // It was made, but came too late, or was taken away since then.
        let lost = !view.has_preview() && self.previewing.is_none() && self.preview_error.is_none();
        if !wanted || lost {
            self.previewed = None;
        }
        let made = made && !lost;
        if !wanted || made {
            if !wanted && let Some(control) = self.previewing.take() {
                control.stop();
            }
            return;
        }
        if let Some(control) = &self.previewing {
            // Of something else. Its answer comes soon.
            control.stop();
            return;
        }
        let (Some(frame), Some(Ok(scope)), Some(subject)) = (frame, &self.scope, &self.subject)
        else {
            return;
        };
        let waits = REST.saturating_sub(self.changed.elapsed());
        if !waits.is_zero() {
            services.tasks.bus.ctx().request_repaint_after(waits);
            return;
        }
        let order = Order {
            manifest: Arc::clone(&self.manifest),
            module: self.module.clone(),
            patient: self.patient,
            values: self.values.clone(),
            scope: Arc::clone(scope),
            front: Some(subject.place.clone()),
            rois: view.rois().for_plugins(),
            preview: true,
        };
        let control = Arc::new(Control::default());
        self.run += 1;
        let (place, run, post) = (self.place, self.run, post.clone());
        self.previewed = Some((frame, self.values.clone()));
        self.preview_error = None;
        self.previewing = Some(Arc::clone(&control));
        let started = services.tasks.detached("plugin-preview", move |_| {
            let made = work::go(order, None, &control).map(|(_, image)| image);
            post.send(Answer::Panel(place, run, Box::new(Step::Preview(made))));
        });
        if let Err(e) = started {
            (self.previewing, self.preview_error) = (None, Some(e));
        }
    }

    fn start(
        &mut self,
        front: Option<roi::Place>,
        window: Option<viewer_types::Window>,
        rois: Vec<Drawn>,
        services: Services,
        post: &Post<Answer>,
    ) {
        let Some(Ok(scope)) = &self.scope else {
            return;
        };
        if let Some(control) = self.previewing.take() {
            control.stop();
        }
        let order = Order {
            manifest: Arc::clone(&self.manifest),
            module: self.module.clone(),
            patient: self.patient,
            values: self.values.clone(),
            scope: Arc::clone(scope),
            front,
            rois,
            preview: false,
        };
        let control = Arc::new(Control::default());
        self.running = Some(Arc::clone(&control));
        (self.shown, self.table_said) = (None, None);
        self.run += 1;
        let (place, run, post) = (self.place, self.run, post.clone());
        let library = services.library.clone();
        let (study, title) = (scope.study, self.title());
        let images = self.gives_images();
        let started = services.tasks.detached("plugin", move |_| {
            let work = || {
                let failed = |e| Failure::Plugin(Ended::Unwritable(e));
                let writer = match images {
                    true => Some(Writer::new(&library, title, window).map_err(failed)?),
                    false => None,
                };
                let writer = writer.map(Arc::new);
                let done = work::go(order, writer.clone(), &control);
                let (made, _) = done.map_err(Failure::Plugin)?;
                let series = match writer {
                    Some(writer) => {
                        let taken = writer.take(&library, study);
                        Some(taken.map_err(|(why, there)| Failure::Library(why, there))?)
                    }
                    None => None,
                };
                Ok(Finished {
                    output: made.output,
                    rois: made.rois,
                    series,
                    note: made.note,
                })
            };
            let done = work();
            post.send(Answer::Panel(place, run, Box::new(Step::Done(done))));
        });
        if let Err(e) = started {
            (self.running, self.shown) = (None, Some(Err(e)));
        }
    }

    /// Returns what is to be noted about the plug-in: its hash, and how its run ended.
    pub fn receive(&mut self, step: Step, services: Services) -> Option<(String, Option<String>)> {
        match step {
            Step::Scope(scope) => {
                self.reading = None;
                self.scope = Some(scope);
                None
            }
            Step::Preview(made) => {
                self.previewing = None;
                match made {
                    Ok(Some(image)) => self.preview = Some(image),
                    Ok(None) => self.preview_error = Some("There is no image.".into()),
                    // The next one begins at once.
                    Err(Ended::Cancelled) => self.previewed = None,
                    Err(e) => self.preview_error = Some(e.to_string()),
                }
                None
            }
            Step::Done(done) => {
                self.running = None;
                let changed = || {
                    services.ask(Request::StudyChanged(self.study));
                    services.ask(Request::LibraryChanged);
                };
                let (shown, error) = match done {
                    Ok(done) => {
                        if done.series.is_some() {
                            changed();
                        }
                        self.new_rois = done.rois;
                        let shown = Shown {
                            message: done.output.message,
                            table: done.output.table,
                            widths: None,
                            rois: 0,
                            series: done.series,
                            note: done.note,
                        };
                        (Ok(shown), None)
                    }
                    Err(Failure::Plugin(Ended::Cancelled)) => {
                        (Err(Ended::Cancelled.to_string()), None)
                    }
                    Err(Failure::Plugin(e)) => (Err(e.to_string()), Some(e.to_string())),
                    Err(Failure::Library(why, there)) => {
                        changed();
                        let text = match there {
                            0 => format!("The images were not saved: {why}."),
                            n => format!("Only {n} images were saved, then: {why}."),
                        };
                        (Err(text), None)
                    }
                };
                let stopped = matches!(&shown, Err(e) if *e == Ended::Cancelled.to_string());
                self.shown = Some(shown);
                (!stopped).then(|| (self.hash.clone(), error))
            }
            Step::TableSaved(saved) => {
                self.table_said = Some(saved);
                None
            }
        }
    }

    /// Begins, as the button does.
    pub fn begin(&mut self) {
        if self.is_ready() {
            self.wants_run = true;
        }
    }

    fn is_ready(&self) -> bool {
        matches!(self.scope, Some(Ok(_))) && self.running.is_none() && !self.wants_run
    }

    // Drawing

    /// Over the images: at the right of what they have free, away from other controls.
    pub fn float(&mut self, ui: &Ui, cx: &mut FeatureContext) {
        let Some(free) = self.free else {
            return;
        };
        let ctx = ui.ctx();
        let free = free.intersect(ctx.content_rect()).shrink(8.0);
        let width = WIDTH + 36.0;
        let size = self.card.map_or(vec2(width, 200.0), |c| c.size());
        let mut usual = pos2(free.right() - width, free.top());
        let column = Rect::from_min_max(usual, free.right_bottom());
        // What else is there, such as the name or the place in the body, is not to be covered.
        let others = places_taken(ctx).into_iter();
        let others = others.filter(|r| Some(*r) != self.card);
        let others = others.chain(self.texts.iter().copied());
        let mut others: Vec<Rect> = others.filter(|r| r.intersects(column)).collect();
        others.sort_by(|a, b| a.top().total_cmp(&b.top()));
        for other in &others {
            if other.top() < usual.y + 12.0 {
                usual.y = usual.y.max(other.bottom() + 8.0);
            }
        }
        // The texts at the bottom go above the card where it reaches them, a frame later. They
        // need their place back, or both would go out of each other's way for ever.
        let pushed = |r: &Rect| {
            let mut gaps = self.tops.iter().map(|top| top - r.bottom());
            gaps.any(|gap| (0.0..7.0).contains(&gap))
        };
        if self.texts.iter().any(pushed) {
            self.low = LOW;
            usual.y = free.top() + self.top;
        } else {
            self.top = usual.y - free.top();
            if !self.texts.is_empty() {
                let home = |r: &&Rect| r.intersects(column) && r.bottom() > free.bottom() - 40.0;
                let tops = self.texts.iter().filter(home).map(|r| r.top());
                self.low = free.bottom() - tops.fold(free.bottom(), f32::min);
            }
        }
        let below = others
            .iter()
            .map(|r| r.top())
            .chain([free.bottom() - self.low]);
        let below = below.filter(|t| *t > usual.y + 160.0);
        let bottom = below.fold(free.bottom(), f32::min) - LETTER;
        let most = |at: egui::Pos2| {
            (if at.x > usual.x - 40.0 {
                bottom
            } else {
                free.bottom()
            }) - at.y
        };
        let mut at = usual + self.moved;
        at.x = at.x.clamp(free.left(), usual.x.max(free.left()));
        let lowest = free.bottom() - size.y.min(free.bottom() - usual.y);
        at.y = at.y.clamp(free.top(), lowest.max(free.top()));
        // What does not move because of an edge is not caught up later. When only the room
        // changes, it goes back to where it was as soon as it can.
        if std::mem::take(&mut self.dragged) {
            self.moved = at - usual;
        }
        self.tops.rotate_right(1);
        self.tops[0] = at.y;
        if self.tops.iter().any(|top| *top != at.y) {
            ctx.request_repaint();
        }
        let height = most(at).max(140.0);
        let area = Area::new(Id::unique(("plug-in", self.place)))
            .order(Layer::Middle)
            .fixed_pos(at)
            .constrain_to(ctx.content_rect())
            .info(toolbar::floating_info())
            .fade_in(false)
            .enabled(ui.is_enabled())
            .show(ctx, |ui| {
                floating_style(ui);
                // An area has only the size of the frame before, and a list in it never grows.
                ui.set_max_size(vec2(width, height));
                widgets::card(ui, |ui| {
                    ui.set_width(WIDTH);
                    self.head(ui);
                    // The button is always in sight.
                    let rest = height - (ui.cursor().top() - at.y) - 14.0 - self.foot;
                    ScrollArea::vertical()
                        .max_height(rest.max(60.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| self.content(ui, cx));
                    let top = ui.cursor().top();
                    self.buttons(ui);
                    self.foot = ui.cursor().top() - top;
                });
            });
        let card = area.response.rect;
        if self.card.is_none_or(|c| c != card) {
            self.card = Some(card);
            ctx.request_repaint();
        }
        take_place(ctx, card);
    }

    /// Name and version. The card is moved here.
    fn head(&mut self, ui: &mut Ui) {
        let height = Size::Small.control().min(34.0);
        ui.horizontal(|ui| {
            let size = vec2(WIDTH - height - 4.0, height);
            let (rect, response) = ui.allocate_exact_size(size, Sense::drag());
            let title = self.title();
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &title));
            let words = widgets::line(ui, &title, look::LARGE, Weight::Semi, INK, size.x);
            let at = rect.left_center() - vec2(0.0, words.size().y / 2.0);
            ui.painter().galley(at, words, INK);
            self.moved += response.drag_delta();
            self.dragged |= response.dragged();
            response.on_hover_cursor(egui::CursorIcon::Grab);
            if plain(ui, height, Glyph::Close, false, "Close the plug-in", "").clicked() {
                self.end();
                ui.ctx().request_repaint();
            }
        });
    }

    /// The same as a tab.
    pub fn page(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        page(ui, cx.own_window, |ui| {
            page_look(ui);
            Frame::new().inner_margin(Margin::same(20)).show(ui, |ui| {
                ui.heading(self.title());
                ui.add_space(8.0);
                part().show(ui, |ui| {
                    let width = ui.available_width().min(640.0);
                    ui.set_width(width);
                    ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            self.content(ui, cx);
                            self.buttons(ui);
                        });
                });
            });
        });
    }

    fn content(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        let by = format!("by {}, not checked by us", self.manifest.author);
        small(ui, &by, DIM);
        if self.shown.is_some() {
            self.results(ui, cx);
        } else if !self.manifest.description.is_empty() {
            small(ui, &self.manifest.description, INK);
        }
        ui.add_space(4.0);
        let idle = self.running.is_none();
        let manifest = Arc::clone(&self.manifest);
        let before = self.values.clone();
        ui.add_enabled_ui(idle, |ui| {
            for parameter in &manifest.parameters {
                if let Some(value) = self.values.get_mut(&parameter.id) {
                    ui.push_id(&parameter.id, |ui| control(ui, parameter, value));
                }
            }
            if !manifest.parameters.is_empty()
                && self.values != manifest.defaults()
                && button(ui, "Usual values", true).clicked()
            {
                self.values = manifest.defaults();
            }
        });
        if before != self.values {
            self.changed = Instant::now();
        }
        self.about_preview(ui);
        ui.add_space(4.0);
        self.about_images(ui);
    }

    fn about_preview(&mut self, ui: &mut Ui) {
        if !self.gives_images() || matches!(self.place, Place::Tab(_)) {
            return;
        }
        ui.checkbox(&mut self.wants_preview, "Preview on this image");
        if !self.wants_preview {
            return;
        }
        if self.subject.as_ref().is_some_and(|s| s.slab) {
            small(ui, "Not with a thick slab. Switch it off to see one.", DIM);
        } else if let Some(error) = &self.preview_error {
            small(ui, error, WARN);
        } else if self.previewing.is_some() {
            small(ui, "The preview is being computed\u{2026}", DIM);
            ui.ctx().request_repaint_after(REST);
        }
    }

    fn about_images(&self, ui: &mut Ui) {
        let images = |n: usize| match n {
            1 => "1 image".to_owned(),
            n => format!("{n} images"),
        };
        let what = match self.manifest.works_on {
            WorksOn::Image => "Works on the image that is shown".to_owned(),
            on => {
                let name = if on == WorksOn::Series {
                    "series"
                } else {
                    "study"
                };
                match &self.scope {
                    Some(Ok(scope)) => {
                        format!("Works on the {name}, {}", images(scope.places.len()))
                    }
                    _ => format!("Works on the {name}"),
                }
            }
        };
        small(ui, &what, DIM);
        match (&self.scope, &self.reading) {
            (Some(Err(e)), _) => small(ui, e, WARN),
            (None, Some((_, done))) => {
                let done = images(done.load(Ordering::Relaxed));
                small(ui, &format!("Reading what is there: {done}"), DIM);
                ui.ctx().request_repaint_after(REST);
            }
            _ => {}
        }
        if let Some(changes) = self.subject.as_ref().and_then(|s| s.changes.as_ref()) {
            let text = format!("It gets the unfiltered images, without: {changes}");
            small(ui, &text, INK);
        }
        if self.gives_images() {
            let text = "The result is a new series. The original stays as it is.";
            small(ui, text, DIM);
        }
        if matches!(self.place, Place::Tab(_)) {
            small(ui, "ROIs are taken along when the study is open.", DIM);
        }
    }

    fn buttons(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        let Some(control) = self.running.clone() else {
            let words = if self.gives_images() {
                "Make series"
            } else {
                "Run"
            };
            let ready = self.is_ready();
            let button = ui.horizontal(|ui| main_button(ui, words, ready)).inner;
            if button.clicked() {
                self.begin();
                ui.ctx().request_repaint();
            }
            return;
        };
        let part = control.progress();
        ui.horizontal(|ui| {
            let stopping = control.cancel.load(Ordering::Relaxed);
            if button(ui, "Stop", !stopping).clicked() {
                control.stop();
            }
            let text = match stopping {
                true => "Stopping\u{2026}".to_owned(),
                false => format!("{:.0} %", f64::from(part) * 100.0),
            };
            ui.label(text);
        });
        theme::progress(ui, ui.available_width(), Some(part));
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }

    fn results(&mut self, ui: &mut Ui, cx: &mut FeatureContext) {
        let title = self.title();
        let shown = match &mut self.shown {
            None => return,
            Some(Err(e)) => {
                ui.add_space(4.0);
                return small(ui, e, WARN);
            }
            Some(Ok(shown)) => shown,
        };
        ui.add_space(6.0);
        if let Some(text) = &shown.message {
            ui.add(egui::Label::new(text).wrap());
        }
        if shown.rois > 0 {
            let text = match shown.rois {
                1 => "1 ROI added. Ctrl Z takes it back.".to_owned(),
                n => format!("{n} ROIs added. Ctrl Z takes them back."),
            };
            small(ui, &text, INK);
        }
        if let Some((series, images)) = shown.series {
            small(ui, &format!("New series with {images} images."), INK);
            if button(ui, "Show the new series", true).clicked() {
                cx.services
                    .ask(Request::OpenStudy(self.study, Some(series)));
            }
        }
        if let Some(table) = &shown.table {
            draw_table(ui, table, &mut shown.widths);
            ui.horizontal(|ui| {
                let text = || {
                    let mark = format!("Made by the plug-in {title}. Not for diagnostic use.");
                    let mark = match &shown.note {
                        Some(note) => format!("{mark} {note}"),
                        None => mark,
                    };
                    let mark = mark.replace([',', ';', '"'], " ");
                    format!("{mark}\r\n{}", table.csv())
                };
                if button(ui, "Copy", true).clicked() {
                    ui.ctx().copy_text(text());
                }
                if button(ui, "Save as CSV\u{2026}", true).clicked() {
                    self.wants_file = Some(text());
                }
            });
        }
        match &self.table_said {
            Some(Ok(())) => small(ui, "The table is saved.", INK),
            Some(Err(e)) => small(ui, e, WARN),
            None => {}
        }
        if let Some(note) = &shown.note {
            small(ui, note, WARN);
        }
        small(
            ui,
            &format!("Made by {title}. Not for diagnostic use."),
            WARN,
        );
    }
}

fn small(ui: &mut Ui, text: &str, color: egui::Color32) {
    let text = RichText::new(text).size(SMALL).color(color);
    ui.add(egui::Label::new(text).wrap());
}

/// The rows of a table as they are drawn, the headings first.
struct Lines<'a> {
    table: &'a Table,
}

impl Lines<'_> {
    fn text(&self, line: usize, column: usize) -> String {
        match line.checked_sub(1) {
            None => self.table.heading(column),
            Some(row) => self.table.text(row, column),
        }
    }

    fn is_number(&self, line: usize, column: usize) -> bool {
        // A heading stands as the first row below it.
        let row = self.table.rows.get(line.saturating_sub(1));
        let cell = row.and_then(|r| r.get(column));
        matches!(cell, Some(viewer_plugin::Cell::Number(_)))
    }

    /// Of all rows, so that the columns stay where they are while the user scrolls. The longest
    /// texts are measured, and another one with wider letters is cut.
    fn widths(&self, ui: &Ui) -> Vec<f32> {
        let columns = 0..self.table.columns.len();
        let width = |column| {
            let lines = 0..=self.table.rows.len();
            let texts = lines.map(|line| self.text(line, column));
            let longest = texts.max_by_key(|t| t.chars().count());
            let texts = [longest.unwrap_or_default(), self.text(0, column)];
            let widths = texts.map(|t| {
                let words = ui
                    .painter()
                    .layout_no_wrap(t, FontId::proportional(SMALL), INK);
                words.size().x
            });
            widths[0].max(widths[1]).ceil() + 2.0
        };
        columns.map(width).collect()
    }
}

fn draw_table(ui: &mut Ui, table: &Table, widths: &mut Option<Vec<f32>>) {
    let title = RichText::new(&table.title).font(look::text(look::NOTE, Weight::Semi));
    ui.add(egui::Label::new(title).wrap());
    let lines = Lines { table };
    let widths = widths.get_or_insert_with(|| lines.widths(ui));
    let height = ui
        .text_style_height(&egui::TextStyle::Body)
        .max(SMALL + 5.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    // Only what is in sight: a table can have 200 000 rows.
    ScrollArea::both()
        .id_salt("table")
        .max_height(260.0)
        .auto_shrink([false, true])
        .show_rows(ui, height, table.rows.len() + 1, |ui, seen| {
            for line in seen {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for (column, width) in widths.iter().enumerate() {
                        let color = if line == 0 { DIM } else { INK };
                        let text = RichText::new(lines.text(line, column));
                        let label = egui::Label::new(text.size(SMALL).color(color)).truncate();
                        let layout = match lines.is_number(line, column) {
                            true => Layout::right_to_left(Align::Center),
                            false => Layout::left_to_right(Align::Center),
                        };
                        ui.allocate_ui_with_layout(vec2(*width, height), layout, |ui| {
                            ui.set_min_size(vec2(*width, height));
                            ui.add(label);
                        });
                    }
                });
            }
        });
}

/// The control for one parameter.
fn control(ui: &mut Ui, parameter: &Parameter, value: &mut Value) {
    let Parameter {
        name, hint, kind, ..
    } = parameter;
    let hinted = |response: egui::Response| {
        if !hint.is_empty() {
            response.on_hover_text(hint);
        }
    };
    let width = ui.available_width();
    match (kind, value) {
        (
            ParameterKind::Number {
                min,
                max,
                decimals,
                unit,
                ..
            },
            Value::Number(v),
        ) => {
            small(ui, name, DIM);
            ui.spacing_mut().slider_width = width - 96.0;
            let decimals = usize::from(*decimals);
            let mut slider = Slider::new(v, *min..=*max).fixed_decimals(decimals);
            slider = slider.step_by(10f64.powi(-(decimals as i32)));
            if !unit.is_empty() {
                slider = slider.suffix(format!(" {unit}"));
            }
            let slider = ui.add(slider);
            let (enabled, now) = (ui.is_enabled(), *v);
            slider.widget_info(|| WidgetInfo::slider(enabled, now, name));
            hinted(slider);
        }
        (ParameterKind::Choice { options, .. }, Value::Text(v)) => {
            small(ui, name, DIM);
            let shown = options.iter().find(|o| o.id == *v);
            let shown = shown.map_or("", |o| o.name.as_str());
            let list = ComboBox::from_id_salt("choice")
                .width(width - 8.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    for option in options {
                        ui.selectable_value(v, option.id.clone(), &option.name);
                    }
                });
            let enabled = ui.is_enabled();
            list.response
                .widget_info(|| WidgetInfo::labeled(egui::Role::ComboBox, enabled, name));
            hinted(list.response);
        }
        (ParameterKind::Switch { .. }, Value::Switch(v)) => hinted(ui.checkbox(v, name)),
        (ParameterKind::Text { longest, .. }, Value::Text(v)) => {
            small(ui, name, DIM);
            let edit = TextEdit::singleline(v)
                .char_limit(*longest as usize)
                .desired_width(width - 12.0);
            hinted(ui.add(edit));
        }
        _ => {}
    }
}
