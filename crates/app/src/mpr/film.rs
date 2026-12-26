//! What can follow each other in a view of MPR: planes through the volume, the plane turning
//! about a line in it, or the phases of a series in time. As a movie, or as a new series.
//!
//! The images are the derived ones of [`super::save`], and a movie is drawn from them like
//! every other one, with the side letters and the line that it is not for diagnostic use.

use super::save::{Content, Flat, MOST, Movie, Order, across, raster};
use super::scene::{Scene, name};
use crate::movie::{DPI, Format, Size};
use crate::tasks::Services;
use crate::volume3d::{ask_file, with_extension};
use eframe::egui::FontDefinitions;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use viewer_mpr::{Grid, PhaseStatus, SeriesVolume, TimePlan, View};
use viewer_types::{PlaneGeometry, Vec3, cross, dot};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Planes,
    Turn,
    Phases,
}

/// The choices for the next one.
pub struct Filming {
    pub route: Route,
    /// 180 or 360.
    pub degrees: f64,
    pub count: usize,
    /// Which of the other two views has its line as the axis.
    pub about: usize,
    pub per_second: f64,
    pub names: bool,
    /// What was in the view when somebody asked for a file, and the answer.
    pub(super) asking: Option<(Box<Order>, Format, Receiver<Option<PathBuf>>)>,
}

impl Default for Filming {
    fn default() -> Self {
        Self {
            route: Route::Planes,
            degrees: 180.0,
            count: 36,
            about: 0,
            per_second: 10.0,
            names: false,
            asking: None,
        }
    }
}

/// Right-handed about a unit axis.
fn rotated(v: Vec3, axis: Vec3, radians: f64) -> Vec3 {
    let (s, c) = radians.sin_cos();
    let side = cross(axis, v);
    let k = dot(axis, v) * (1.0 - c);
    std::array::from_fn(|i| v[i] * c + side[i] * s + axis[i] * k)
}

/// The plane with everything in it turned about a line through `center`.
fn turned(plane: &PlaneGeometry, center: Vec3, axis: Vec3, radians: f64) -> PlaneGeometry {
    let from: Vec3 = std::array::from_fn(|i| plane.origin[i] - center[i]);
    let from = rotated(from, axis, radians);
    PlaneGeometry {
        origin: std::array::from_fn(|i| center[i] + from[i]),
        row_dir: rotated(plane.row_dir, axis, radians),
        col_dir: rotated(plane.col_dir, axis, radians),
        ..*plane
    }
}

/// So many planes in even steps, the first one as it is. All have the same part of the view,
/// in which whatever one of them has of the volume is seen.
fn turn(
    grid: &Grid,
    (plane, size): (&PlaneGeometry, [u32; 2]),
    (center, axis): (Vec3, Vec3),
    degrees: f64,
    count: usize,
) -> Option<Vec<Flat>> {
    let angle = |i: usize| (degrees * i as f64 / count as f64).to_radians();
    let planes: Vec<_> = (0..count)
        .map(|i| turned(plane, center, axis, angle(i)))
        .collect();
    let mut all: Option<[[f64; 2]; 2]> = None;
    for part in planes.iter().filter_map(|p| across(grid, p, size)) {
        all = Some(match all {
            None => part,
            Some(all) => {
                std::array::from_fn(|i| [all[i][0].min(part[i][0]), all[i][1].max(part[i][1])])
            }
        });
    }
    let all = all?;
    Some(planes.iter().map(|p| raster(grid, p, all)).collect())
}

/// One place in all phases. Those that are in memory are not read again.
pub struct Phases {
    pub plan: Arc<TimePlan>,
    pub there: Vec<Option<Arc<SeriesVolume>>>,
    pub flat: Flat,
}

impl Phases {
    /// Main memory for those that have to be read, one after the other.
    fn needs(&self) -> u64 {
        let missing = self.there.iter().enumerate().filter(|t| t.1.is_none());
        let stacks = missing.filter_map(|(p, _)| self.plan.stack(p));
        stacks.map(|s| s.peak_bytes()).max().unwrap_or(0)
    }
}

impl Scene {
    /// The line about which the plane of a view turns: where it meets another view.
    fn axis_of_turn(&self, view: View, about: usize) -> Option<Vec3> {
        let planes = self.planes.get();
        let other = view.others()[about.min(1)];
        let line = cross(planes.normal(view), planes.normal(other));
        let length = dot(line, line).sqrt();
        (length > 1e-3).then(|| line.map(|v| v / length))
    }

    /// Images of the active view that follow each other, as they were chosen.
    pub fn sequence(&mut self, room: u64) -> Result<Order, String> {
        let view = self.active;
        let (route, count) = (self.filming.route, self.filming.count);
        match route {
            Route::Planes => {
                let range = self.range(view);
                self.several_planes(view, &range)
            }
            Route::Turn => {
                if !(2..=MOST).contains(&count) {
                    return Err(format!("{count} images are too few or too many"));
                }
                let about = self.filming.about;
                let axis = self.axis_of_turn(view, about);
                let axis =
                    axis.ok_or("both planes are parallel, so there is no line to turn about")?;
                let (out, planes) = (self.planes.output(view), self.planes.get());
                let how = (planes.crosshair(), axis);
                let degrees = self.filming.degrees;
                let all = turn(planes.grid(), (&out.plane, out.size), how, degrees, count);
                let all = all.ok_or("nothing of the volume is in sight")?;
                let other = view.others()[about.min(1)];
                let other = name(other, planes.normal(other)).to_lowercase();
                let mut order = self.planes_order(view, all, None)?;
                order.title += ", turning";
                order.marks.push(format!(
                    "Each image is turned by {:.2} degrees more than the one before, about the \
                     line where the first plane meets the {other} one",
                    degrees / count as f64
                ));
                Ok(order)
            }
            Route::Phases => {
                let Some(time) = &self.time else {
                    return Err("this is not a series in time".into());
                };
                let one = self.one_plane(view)?;
                let Content::Flat(flat, _) = &one.content else {
                    return Err("the plane is not flat".into());
                };
                let ready = |p| match time.store.get(p) {
                    PhaseStatus::Ready(volume) => Some(volume),
                    _ => None,
                };
                let phases = Phases {
                    plan: time.store.shared_plan(),
                    there: (0..time.len()).map(ready).collect(),
                    flat: flat[0],
                };
                let needs = phases.needs();
                if needs > room {
                    return Err(format!(
                        "not all phases fit in memory, and reading the others one after the \
                         other needs {} MB more, but {} MB are left for volumes",
                        needs.div_ceil(1 << 20),
                        room >> 20
                    ));
                }
                let title = one.title.split(", phase").next().unwrap_or_default();
                Ok(Order {
                    title: format!("{title}, all phases"),
                    content: Content::Phases(Box::new(phases)),
                    ..one
                })
            }
        }
    }

    /// Keeps what is in the view now, and asks for a file.
    pub fn ask_for_movie(&mut self, room: u64, services: &Services) -> Result<(), String> {
        let order = self.sequence(room)?;
        let ctx = services.tasks.bus.ctx().clone();
        let wake = move || ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
        let (format, answer) = ask_file("Save the movie", "mpr.mp4", services, wake)?;
        self.filming.asking = Some((Box::new(order), format, answer));
        Ok(())
    }

    /// What was in the view, and the file that the user has chosen for it, once.
    pub fn movie_file(&mut self) -> Option<(Order, Format, PathBuf)> {
        let picked = self.filming.asking.as_ref()?.2.try_recv();
        if picked == Err(TryRecvError::Empty) {
            return None;
        }
        let (order, format, _) = self.filming.asking.take()?;
        let to = picked.ok()??;
        let to = match format {
            Format::Mp4 => match with_extension(&to, "mp4") {
                Ok(to) => to,
                Err(e) => {
                    self.saving.said = Some(Err(e));
                    return None;
                }
            },
            _ => to,
        };
        Some((*order, format, to))
    }

    /// How a movie of the active view is to be, for a file.
    pub fn movie_to(
        &self,
        to: PathBuf,
        format: Format,
        fonts: FontDefinitions,
        per_point: f32,
    ) -> Movie {
        // As large as the view is, with an even number of pixels, which films need.
        let size = self.planes.output(self.active).size;
        let size = size.map(|n| n.clamp(256, 4096) & !1);
        Movie {
            to,
            format,
            rate: self.filming.per_second.clamp(0.5, 60.0),
            size: Size {
                pixels: size,
                dpi: DPI * f64::from(per_point),
            },
            names: self.filming.names,
            fonts,
        }
    }
}
