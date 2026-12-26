//! The pointer and the keys, while an ROI tool is active.

use super::{Canvas, Rois};
use eframe::egui::{self, CursorIcon, Key, Pos2, Response, Ui, Vec2};
use viewer_roi::{Hit, Point, Roi};
use viewer_roi_tools::{
    Change, Event, ImageKey, Modifiers, Outcome, Pointer, Radius, RoiId, Tool, View,
};

/// A tile and its images on the screen.
pub struct Under<'a> {
    pub tile: usize,
    pub response: &'a Response,
    pub canvases: Vec<Canvas>,
}

/// What the held button does.
pub enum Grab {
    /// Drawing on this image of this tile, also when the pointer leaves it.
    Image(usize, ImageKey),
    /// Moves the values of an ROI. The last place of the pointer.
    Label(RoiId, Pos2),
    /// Nothing, and the viewer does not get it either.
    Nothing,
}

/// A short text at the pointer.
pub struct Said {
    pub text: String,
    pub at: Pos2,
    pub until: f64,
}

/// Far outside of any image. The tools then only let go.
const NOWHERE: Pointer = Pointer {
    at: Point::new(1e9, 1e9),
    modifiers: Modifiers {
        shift: false,
        alt: false,
        command: false,
    },
};

fn modifiers(m: egui::Modifiers) -> Modifiers {
    Modifiers {
        shift: m.shift,
        alt: m.alt,
        command: m.command,
    }
}

impl Rois {
    /// Takes the pointer events of a frame in their order. Returns whether the main button is
    /// for the tools now, so that the viewer must not use it.
    pub fn input(&mut self, ui: &Ui, tiles: &[Under]) -> bool {
        if let Some(under) = tiles.iter().find(|u| u.response.secondary_clicked()) {
            let pos = under.response.interact_pointer_pos();
            self.pointed = pos.and_then(|pos| self.at_pointer(under, pos));
        }
        let Some(tool) = self.tool else {
            self.grab = None;
            return false;
        };
        let (events, now) = ui.input(|i| (i.events.clone(), i.time));
        let mut taken = self.grab.is_some();
        for event in events {
            match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: m,
                } => {
                    if pressed && egui::Popup::is_any_open(ui.ctx()) {
                        // It only closes a menu.
                        self.grab = Some(Grab::Nothing);
                        taken = true;
                    } else if pressed {
                        self.press(tool, tiles, pos, modifiers(m), now);
                        taken |= self.grab.is_some();
                    } else {
                        self.release(tiles, pos, modifiers(m), now);
                    }
                }
                egui::Event::PointerMoved(pos) => {
                    let m = ui.input(|i| modifiers(i.modifiers));
                    self.moved(tiles, pos, m, now);
                }
                egui::Event::WindowFocused(false) if self.grab.take().is_some() => {
                    // Nobody will tell when the button is let go.
                    self.key(Event::Escape, None, now);
                }
                _ => {}
            }
        }
        for under in tiles {
            if under.response.double_clicked()
                && let Some(pos) = under.response.interact_pointer_pos()
                && let Some(canvas) = under.canvases.iter().find(|c| c.rect.contains(pos))
                && self.can_edit()
            {
                if let Some(id) = self.label_at(under.tile, pos) {
                    self.took(Outcome::Open(id), Some(pos), now);
                    continue;
                }
                let m = ui.input(|i| modifiers(i.modifiers));
                let at = canvas.to_image(pos);
                self.send(
                    canvas,
                    Event::DoubleClick(Pointer { at, modifiers: m }),
                    pos,
                    now,
                );
            }
        }
        self.cursor(ui, tool, tiles);
        taken
    }

    /// Escape, Enter and Delete. False if the key is free for something else.
    pub fn key_pressed(&mut self, ui: &Ui, key: Key) -> bool {
        if self.tool.is_none() {
            return false;
        }
        let event = match key {
            Key::Escape => Event::Escape,
            Key::Enter => Event::Finish,
            Key::Delete | Key::Backspace => Event::Delete,
            _ => return false,
        };
        if event != Event::Escape && !self.can_edit() {
            return false;
        }
        let (at, now) = ui.input(|i| (i.pointer.latest_pos(), i.time));
        if self.key(event, at, now) {
            if event == Event::Escape {
                // The held button does nothing more.
                self.grab = self.grab.take().map(|_| Grab::Nothing);
            }
            return true;
        }
        if event == Event::Escape {
            self.set_tool(None);
            return true;
        }
        false
    }

    /// An event that belongs to no place. False when it did nothing.
    fn key(&mut self, event: Event, at: Option<Pos2>, now: f64) -> bool {
        // The point that Delete takes is on the image of its ROI. For all else any image that
        // is known will do.
        let point = self.editor.active_point(&self.document);
        let key = point.and_then(|(id, _)| self.document.image_of(id));
        let known = key.and_then(|key| self.images.facts(key));
        let Some(facts) = known.or_else(|| self.images.any_facts()).cloned() else {
            return false;
        };
        let view = View {
            image: &facts.info,
            scale: [1.0; 2],
        };
        let outcome = self.editor.handle(&mut self.document, view, event);
        self.took(outcome, at, now)
    }

    fn send(&mut self, canvas: &Canvas, event: Event, at: Pos2, now: f64) -> bool {
        let Some(facts) = self.images.facts(canvas.key).cloned() else {
            return false;
        };
        let view = View {
            image: &facts.info,
            scale: canvas.scale(),
        };
        let outcome = self.editor.handle(&mut self.document, view, event);
        self.took(outcome, Some(at), now)
    }

    /// False when nothing was done with the event.
    fn took(&mut self, outcome: Outcome, at: Option<Pos2>, now: f64) -> bool {
        match outcome {
            Outcome::Ignored => return false,
            Outcome::Preview | Outcome::Cancelled => {}
            Outcome::Selection => self.finish_form(),
            Outcome::Applied(applied) => {
                self.finish_form();
                if !applied.undoable
                    && let Some(at) = at
                {
                    self.say("This step is too large to be undone.", at, now);
                }
                if let [id] = applied.added[..] {
                    let shape = self.document.get(id).map(|r| &r.shape);
                    if matches!(shape, Some(viewer_roi::Shape::Text { .. })) {
                        self.editor.select([id]);
                        self.form.write();
                    }
                }
            }
            Outcome::Open(id) => {
                self.finish_form();
                self.editor.select([id]);
                self.form.write();
            }
            Outcome::Refused(why) => {
                if let Some(at) = at {
                    self.refuse(why, at, now);
                }
            }
        }
        true
    }

    /// The ROI whose line, handle, painted pixels or values are there, with or without a tool.
    fn at_pointer(&self, under: &Under, pos: Pos2) -> Option<RoiId> {
        let mut labels = self.labels.iter().rev();
        let label = labels.find(|l| l.tile == under.tile && l.rect.contains(pos));
        if let Some(id) = label.and_then(|l| l.id) {
            return Some(id);
        }
        let canvas = under.canvases.iter().find(|c| c.rect.contains(pos))?;
        let view = View {
            image: &self.images.facts(canvas.key)?.info,
            scale: canvas.scale(),
        };
        let at = canvas.to_image(pos);
        if let Some((id, _)) = self.editor.grip(&self.document, view, at) {
            return Some(id);
        }
        let (id, _) = self.editor.hit(&self.document, view, at)?;
        let brush = |roi: &std::sync::Arc<Roi>| matches!(roi.shape, viewer_roi::Shape::Brush(_));
        self.document.get(id).is_some_and(brush).then_some(id)
    }

    fn on_label(&self, tile: usize, pos: Pos2) -> bool {
        self.label_at(tile, pos).is_some()
    }

    /// They can be moved, as nobody draws on what they cover. Brush, eraser and repulsor go on
    /// below.
    fn label_at(&self, tile: usize, pos: Pos2) -> Option<RoiId> {
        let paints = [Tool::Brush, Tool::Eraser, Tool::Repulsor].map(Some);
        if paints.contains(&self.tool) || self.editor.is_active() {
            return None;
        }
        let mut labels = self.labels.iter().rev();
        let label = labels.find(|l| l.tile == tile && l.rect.contains(pos))?;
        let moves = label.card || self.tool == Some(Tool::Select);
        label.id.filter(|_| moves)
    }

    fn press(&mut self, tool: Tool, tiles: &[Under], pos: Pos2, m: Modifiers, now: f64) {
        let on = |u: &&Under| u.response.contains_pointer() && u.response.rect.contains(pos);
        let Some(under) = tiles.iter().find(on) else {
            return;
        };
        let Some(canvas) = under.canvases.iter().find(|c| c.rect.contains(pos)) else {
            // No image is there, and nothing to do for the viewer either.
            self.grab = Some(Grab::Nothing);
            return;
        };
        self.grab = Some(Grab::Nothing);
        let beside = m.shift && tool != Tool::Select;
        let label = self.label_at(under.tile, pos).filter(|_| !beside);
        if let Some(id) = label {
            self.finish_form();
            self.editor.select([id]);
            let mut labels = self.labels.iter();
            if let Some(l) = labels.find(|l| l.tile == under.tile && l.id == Some(id)) {
                // It goes on from where it is.
                self.moved_labels.insert(id, l.rect.min - l.base);
            }
            self.grab = Some(Grab::Label(id, pos));
            return;
        }
        if self.plant(canvas, pos) {
            return;
        }
        let at = canvas.to_image(pos);
        let Some(facts) = self.images.facts(canvas.key).cloned() else {
            let why = match self.images.known(canvas.key) {
                Some(super::images::Known::No(why)) => why.clone(),
                _ => "The description of the image is being read.".into(),
            };
            self.say(why, pos, now);
            return;
        };
        if let Some(why) = self.refusal() {
            let view = View {
                image: &facts.info,
                scale: canvas.scale(),
            };
            if m.alt || m.command {
                // The image can still be moved.
                self.grab = None;
            } else if tool == Tool::Select {
                // Looking is allowed.
                let hit = self.editor.hit(&self.document, view, at);
                self.editor.select(hit.map(|h| h.0));
            } else {
                self.say(why, pos, now);
            }
            return;
        }
        if self.send(canvas, Event::Down(Pointer { at, modifiers: m }), pos, now) {
            self.grab = Some(Grab::Image(under.tile, canvas.key));
        } else {
            // For the viewer.
            self.grab = None;
        }
    }

    fn moved(&mut self, tiles: &[Under], pos: Pos2, m: Modifiers, now: f64) {
        match &mut self.grab {
            Some(Grab::Nothing) => {}
            Some(Grab::Label(id, last)) => {
                let by = pos - *last;
                *last = pos;
                *self.moved_labels.entry(*id).or_insert(Vec2::ZERO) += by;
            }
            Some(Grab::Image(tile, key)) => {
                let (tile, key) = (*tile, *key);
                if let Some(canvas) = find(tiles, tile, key) {
                    let at = canvas.to_image(pos);
                    self.send(canvas, Event::Move(Pointer { at, modifiers: m }), pos, now);
                }
            }
            None => {
                // The next part of a polygon follows the pointer.
                let mut canvases = tiles.iter().flat_map(|u| &u.canvases);
                if self.editor.is_active()
                    && let Some(canvas) = canvases.find(|c| c.rect.contains(pos))
                {
                    let at = canvas.to_image(pos);
                    self.send(canvas, Event::Move(Pointer { at, modifiers: m }), pos, now);
                }
            }
        }
    }

    fn release(&mut self, tiles: &[Under], pos: Pos2, m: Modifiers, now: f64) {
        let Some(Grab::Image(tile, key)) = self.grab.take() else {
            return;
        };
        match find(tiles, tile, key) {
            Some(canvas) => {
                let at = canvas.to_image(pos);
                self.send(canvas, Event::Up(Pointer { at, modifiers: m }), pos, now);
            }
            // The image is gone from the screen.
            None => {
                self.key(Event::Up(NOWHERE), Some(pos), now);
            }
        }
    }

    /// What a press there would do: something with an ROI, or with the image while Ctrl or Alt
    /// is held.
    fn tells(&self, ui: &Ui, canvas: &Canvas, pos: Pos2) -> Option<CursorIcon> {
        if self.grab.is_some() || self.editor.is_active() {
            return None;
        }
        let facts = self.images.facts(canvas.key)?;
        let view = View {
            image: &facts.info,
            scale: canvas.scale(),
        };
        let m = ui.input(|i| modifiers(i.modifiers));
        let p = Pointer {
            at: canvas.to_image(pos),
            modifiers: m,
        };
        if self.editor.is_for_viewer(&self.document, view, p) {
            let moves = m.command && !m.alt;
            return Some(if moves {
                CursorIcon::Grab
            } else {
                CursorIcon::Default
            });
        }
        let (_, hit) = self.editor.grip_of_tool(&self.document, view, p)?;
        Some(match hit {
            Hit::Handle(_) => CursorIcon::PointingHand,
            _ => CursorIcon::Move,
        })
    }

    fn cursor(&mut self, ui: &Ui, tool: Tool, tiles: &[Under]) {
        let hovered = tiles.iter().find(|u| u.response.contains_pointer());
        let (Some(under), Some(pos)) = (hovered, ui.input(|i| i.pointer.latest_pos())) else {
            return;
        };
        let canvas = under.canvases.iter().find(|c| c.rect.contains(pos));
        let told = canvas.and_then(|c| self.tells(ui, c, pos));
        let icon = match tool {
            _ if self.on_label(under.tile, pos) => CursorIcon::Grab,
            _ if told.is_some() => told.unwrap_or_default(),
            Tool::Select => {
                let facts = canvas.and_then(|c| Some((c, self.images.facts(c.key)?)));
                let hit = facts.and_then(|(c, facts)| {
                    let view = View {
                        image: &facts.info,
                        scale: c.scale(),
                    };
                    self.editor.hit(&self.document, view, c.to_image(pos))
                });
                match hit.map(|h| h.1) {
                    Some(Hit::Handle(_)) => CursorIcon::Crosshair,
                    Some(_) => CursorIcon::Move,
                    None => CursorIcon::Default,
                }
            }
            Tool::Text => CursorIcon::Text,
            // A circle is drawn instead.
            Tool::Brush | Tool::Eraser if canvas.is_some() => CursorIcon::None,
            Tool::Repulsor if self.editor.is_active() => CursorIcon::None,
            _ => CursorIcon::Crosshair,
        };
        ui.ctx().set_cursor_icon(icon);
    }

    /// Draws as the pointer does, for `--flow`. The points are in pixels of the first image of
    /// the tile, and pass through their places on the screen.
    pub fn draw(
        &mut self,
        tile: usize,
        tool: Tool,
        points: &[[f64; 2]],
        clicks: bool,
    ) -> Result<(), String> {
        self.set_tool(Some(tool));
        // What was said before is no refusal of this.
        self.message = None;
        let on = self.on_screen.iter().position(|c| c.0 == tile);
        let (_, canvas) = self.on_screen.remove(on.ok_or("no image is shown")?);
        let steps = |point: &[f64; 2]| {
            let pos = canvas.to_screen(Point::new(point[0], point[1]));
            let modifiers = Modifiers::default();
            let at = canvas.to_image(pos);
            (Pointer { at, modifiers }, pos)
        };
        let mut done = true;
        for (i, point) in points.iter().enumerate() {
            let (p, pos) = steps(point);
            if i == 0 || clicks {
                self.editor.draw_anew();
                done &= self.send(&canvas, Event::Down(p), pos, 0.0);
            } else {
                done &= self.send(&canvas, Event::Move(p), pos, 0.0);
            }
            if clicks || i + 1 == points.len() {
                done &= self.send(&canvas, Event::Up(p), pos, 0.0);
            }
        }
        self.on_screen.insert(0, (tile, canvas));
        if clicks {
            // Ends a polygon. The others are complete.
            self.key(Event::Finish, None, 0.0);
        }
        let refused = self.message.take().map(|m| m.text);
        match refused {
            Some(why) => Err(why),
            None if done => Ok(()),
            None => Err(format!("{tool:?} did nothing")),
        }
    }

    /// Adds ROIs to the first image of a tile as one step, for `--flow`.
    pub fn put(&mut self, tile: usize, all: impl IntoIterator<Item = Roi>) -> Result<(), String> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let image = on.ok_or("no image is shown")?.1.key;
        let all = all.into_iter().map(|roi| Change::Add { image, roi });
        let done = self.document.apply(all).map_err(|e| e.to_string())?;
        done.undoable
            .then_some(())
            .ok_or("too large to undo".into())
    }

    /// Selects all on the first image of a tile, for `--flow`.
    pub fn select_all_on(&mut self, tile: usize) -> Result<(), String> {
        let on = self.on_screen.iter().find(|c| c.0 == tile);
        let image = on.ok_or("no image is shown")?.1.key;
        self.set_tool(Some(Tool::Select));
        let all: Vec<RoiId> = self.document.rois(image).map(|r| r.0).collect();
        self.editor.select(all);
        Ok(())
    }

    /// The radius of the brush in pixels of the image.
    pub(super) fn brush_radius(&self) -> f64 {
        match self.editor.settings.brush {
            Radius::Pixels(r) => r,
            Radius::Millimetres(r) => r,
        }
    }
}

fn find<'a>(tiles: &'a [Under], tile: usize, key: ImageKey) -> Option<&'a Canvas> {
    let under = tiles.iter().find(|u| u.tile == tile)?;
    under.canvases.iter().find(|c| c.key == key)
}
