//! "Export to XML" of Horos, and reading such files. They have the points of ROIs, the numbers
//! of their images in the series, and what was measured. Kind, colour and line are not in them.

use super::floating::told;
use super::horos_file::{OfImage, is_on_image, read};
use super::images::{Facts, Place};
use super::store::count;
use super::{Rois, list, values};
use crate::films;
use crate::settings::write_whole;
use crate::theme;
use eframe::egui::{Align, Button, Label, Link, RichText, Ui};
use std::collections::BTreeMap;
use std::path::Path;
use viewer_engine::{CancelToken, FrameSource};
use viewer_migrate::{LARGEST_ROI_XML, XmlRoi, read_roi_xml, write_roi_xml};
use viewer_roi::{Channel, LengthUnit, Roi, Shape, Spacing, pixel_values};
use viewer_roi_tools::{ImageKey, Style};
use viewer_types::Frame;

/// Values of pixels in one file. With more, only what is measured is written.
const MOST_VALUES: usize = 1_000_000;
/// Names in one line.
const NAMED: usize = 8;

/// ROIs of files, before they are added.
#[derive(Clone, Debug, Default)]
pub struct Offered {
    /// By the images that they would go on.
    pub images: BTreeMap<u32, OnImage>,
    /// What does not fit.
    pub unfit: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct OnImage {
    pub key: ImageKey,
    pub rois: Vec<Roi>,
    /// The file has the number of the image. Otherwise it is the one that was shown.
    pub by_number: bool,
}

impl Offered {
    pub fn is_empty(&self) -> bool {
        self.images.is_empty() && self.unfit.is_empty()
    }

    pub fn count(&self) -> usize {
        self.images.values().map(|i| i.rois.len()).sum()
    }

    pub fn add(&mut self, other: Self) {
        for (number, mut on) in other.images {
            match self.images.get_mut(&number) {
                Some(there) if there.key == on.key => {
                    there.rois.append(&mut on.rois);
                    there.by_number |= on.by_number;
                }
                // Of another series, by an earlier file.
                _ => {
                    self.images.insert(number, on);
                }
            }
        }
        self.unfit.extend(other.unfit);
    }
}

/// Reads a file, and finds the images of its ROIs. Those without a number are for the image
/// that is shown.
pub(super) fn open(
    out: &mut Offered,
    path: &Path,
    name: &str,
    (key, facts): (ImageKey, &Facts),
    series: Option<&[(ImageKey, Place)]>,
    images: &films::Source,
    style: &Style,
) -> Result<(), String> {
    let found = read_roi_xml(&read(path, LARGEST_ROI_XML)?).map_err(|e| e.to_string())?;
    let rois = |n| count(n, "ROI", "ROIs");
    if found.refused > 0 {
        let text = format!("{} in {name} cannot be read.", rois(found.refused));
        out.unfit.push(text);
    }
    let mut by_image: BTreeMap<Option<u32>, Vec<XmlRoi>> = BTreeMap::new();
    for roi in found.rois {
        by_image.entry(roi.slice).or_default().push(roi);
    }
    let series = series.unwrap_or_default();
    if series.is_empty() && by_image.keys().any(Option::is_some) {
        return Err("the order of the images of this series is not known".into());
    }
    let (mut beyond, mut outside) = (0, 0);
    let mut added = Offered::default();
    for (slice, all) in by_image {
        let read;
        let (number, key, facts) = match slice {
            None => {
                let at = series.iter().position(|s| s.0 == key);
                (at.map_or(1, |i| i as u32 + 1), key, facts)
            }
            Some(slice) => {
                let Some((key, place)) = series.get(slice as usize - 1) else {
                    beyond += all.len();
                    continue;
                };
                read = Facts::read(*key, place, images)?;
                (slice, *key, &read)
            }
        };
        let shaped = all.into_iter().filter_map(|one| {
            let shape = one.shape()?;
            Some(Roi {
                name: one.name,
                comments: one.comments,
                ..style.roi(shape)
            })
        });
        let (rois, away): (Vec<_>, Vec<_>) = shaped.partition(|r| is_on_image(r, facts));
        outside += away.len();
        if !rois.is_empty() {
            let on = OnImage {
                key,
                rois,
                by_number: slice.is_some(),
            };
            let images = BTreeMap::from([(number, on)]);
            let unfit = Vec::new();
            added.add(Offered { images, unfit });
        }
    }
    if beyond > 0 {
        added.unfit.push(format!(
            "{} of {name} left out: this series has only {}.",
            rois(beyond),
            count(series.len(), "image", "images")
        ));
    }
    if outside > 0 {
        added.unfit.push(format!(
            "{} of {name} left out: they do not touch their image.",
            rois(outside)
        ));
    }
    out.add(added);
    Ok(())
}

impl Rois {
    /// What was found in files with XML, until it is added or refused.
    pub(super) fn offered_window(&mut self, ui: &Ui) {
        let Some(offered) = &self.offered else {
            return;
        };
        let here = self.active_canvas().map(|c| c.key);
        let first = offered.images.values().next();
        let first = first.and_then(|on| self.images.place(on.key));
        let order = self.order.as_ref();
        let series = first.and_then(|place| Some(order?.series_of(place)?.title.clone()));
        let (mut jump, mut add, mut cancel) = (None, false, false);
        let editable = self.refusal();
        let content = |ui: &mut Ui, (): &mut ()| {
            let numbered = offered.images.values().any(|i| i.by_number);
            let text = match numbered {
                true => {
                    "The file does not say to which study and series it belongs, only the \
                     numbers of the images. Make sure that the images are the right ones."
                }
                false => {
                    "The file does not say to which image it belongs. Make sure that the one \
                     that is shown is the right one."
                }
            };
            told(ui, text, theme::WARN);
            ui.add_space(4.0);
            if let Some(series) = &series {
                let text = RichText::new(format!("In the series {series}")).color(theme::DIM);
                ui.add(Label::new(text).truncate());
            }
            for (number, on) in &offered.images {
                let rois = count(on.rois.len(), "ROI", "ROIs");
                if Some(on.key) == here {
                    ui.label(format!("Image {number}, shown now: {rois}"));
                } else {
                    let link = Link::new(format!("Image {number}: {rois}"));
                    let link = ui.add(link).on_hover_text("Show this image");
                    if link.clicked() {
                        jump = Some(on.key);
                    }
                }
                let mut names: Vec<_> = on.rois.iter().map(|r| r.name.as_str()).collect();
                names.retain(|n| !n.is_empty());
                if !names.is_empty() {
                    let more = names.len().saturating_sub(NAMED);
                    names.truncate(NAMED);
                    let mut text = names.join(", ");
                    if more > 0 {
                        text += &format!(" and {more} more");
                    }
                    let text = RichText::new(text).color(theme::DIM);
                    ui.add(Label::new(text).truncate());
                }
            }
            if !offered.unfit.is_empty() {
                ui.add_space(4.0);
                ui.label("What does not fit");
                for text in &offered.unfit {
                    told(ui, text.as_str(), theme::WARN);
                }
            }
        };
        let rois = offered.count();
        let foot = |ui: &mut Ui, (): &mut ()| {
            ui.add_space(4.0);
            if let Some(why) = &editable {
                told(ui, why.as_str(), theme::WARN);
            }
            ui.horizontal(|ui| {
                let button = Button::new(format!("Add {}", count(rois, "ROI", "ROIs")));
                add = ui
                    .add_enabled(rois > 0 && editable.is_none(), button)
                    .clicked();
                cancel = ui.button("Cancel").clicked();
            });
        };
        let titles = ["offered", "ROIs of an XML File"];
        let open = self.floating_with_foot(ui, Align::Min, titles, &mut (), content, foot);
        if add {
            self.add_offered();
        } else if cancel || !open {
            self.offered = None;
        }
        let place = jump.and_then(|key| self.images.place(key).cloned());
        if let Some(place) = place
            && let Some(series) = self
                .order
                .as_ref()
                .and_then(|o| Some(o.series_of(&place)?.id))
        {
            self.jump = Some((series, place));
        }
    }

    /// How many there are, for `--flow`.
    pub fn offered_rois(&self) -> Option<usize> {
        self.offered.as_ref().map(Offered::count)
    }

    pub fn add_offered(&mut self) {
        let Some(offered) = self.offered.take() else {
            return;
        };
        let images = offered.images.into_values();
        let rois = images.flat_map(|on| on.rois.into_iter().map(move |roi| (on.key, roi)));
        self.add_opened(rois.collect());
    }
}

/// By the names of Horos, in cm where the size of the pixels is known.
fn summary(roi: &Roi, spacing: Spacing, frame: Option<&Frame>) -> Vec<(&'static str, f64)> {
    let mut all = Vec::new();
    let mut add = |name, value: Option<f64>| all.extend(value.map(|v| (name, v)));
    let known = spacing.unit() == LengthUnit::Millimetre;
    let cm = if known { 10.0 } else { 1.0 };
    if list::has_area(&roi.shape) || matches!(roi.shape, Shape::OpenPolygon(_)) {
        let name = if known { "AreaCM2" } else { "AreaPIX2" };
        add(name, roi.area(spacing).map(|a| a / (cm * cm)));
        let stats = frame.and_then(|f| roi.statistics(f, Channel::Value).ok());
        add("Mean", stats.map(|s| s.mean));
        add("Dev", stats.and_then(|s| s.sd));
        add("Total", stats.map(|s| s.sum));
        add("Min", stats.map(|s| s.min));
        add("Max", stats.map(|s| s.max));
    }
    let length = roi.length(spacing).or_else(|| roi.perimeter(spacing));
    add("Length", length.map(|l| l / cm));
    if matches!(roi.shape, Shape::Angle { .. }) {
        add("Angle", viewer_roi::angle_degrees(&roi.shape, spacing));
    }
    all
}

/// The values under it, or along it.
fn values_of(roi: &Roi, spacing: Spacing, frame: &Frame) -> Vec<f32> {
    let line = matches!(roi.shape, Shape::Length { .. } | Shape::OpenPolygon(_));
    if line {
        let along = roi.profile(frame, Channel::Value, spacing);
        let along = along.map(|p| p.samples).unwrap_or_default();
        return along.iter().filter_map(|s| Some(s.value? as f32)).collect();
    }
    pixel_values(&roi.outline(), frame, Channel::Value).unwrap_or_default()
}

/// `series` has all images in their order. Without it there is one ROI, and no number of an
/// image. Returns what the user has to know.
pub(super) fn write(
    all: &[OfImage],
    series: bool,
    path: &Path,
    images: &films::Source,
) -> Result<String, String> {
    let (mut out, mut lost, mut plain, mut held) = (Vec::new(), 0, 0, 0);
    for (image, slice) in all.iter().zip(1..) {
        if image.rois.is_empty() {
            continue;
        }
        let facts = Facts::read(image.key, &image.place, images)?;
        let spacing = facts.source.spacing;
        let wanted = image.rois.iter().any(|r| values::has_pixels(&r.shape));
        let frame = wanted.then(|| images.decode(&image.place.source, &CancelToken::default()));
        let frame = frame.and_then(Result::ok);
        let frame = frame.as_ref().map(|f| &f.frame);
        for roi in &image.rois {
            let Some(mut one) = XmlRoi::of(roi) else {
                lost += 1;
                continue;
            };
            one.slice = series.then_some(slice);
            one.summary = summary(roi, spacing, frame);
            one.values = frame.map_or_else(Vec::new, |f| values_of(roi, spacing, f));
            held += one.values.len();
            if held > MOST_VALUES {
                out.iter_mut().for_each(|r: &mut XmlRoi| r.values.clear());
                one.values.clear();
            }
            plain += usize::from(!matches!(
                roi.shape,
                Shape::Point(_) | Shape::Length { .. } | Shape::ClosedPolygon(_)
            ));
            out.push(one);
        }
    }
    if out.is_empty() {
        return Err("layers have no points that could be exported".into());
    }
    let mut text = write_roi_xml(&out, series);
    if text.len() as u64 > LARGEST_ROI_XML && held <= MOST_VALUES {
        held = usize::MAX;
        out.iter_mut().for_each(|r| r.values.clear());
        text = write_roi_xml(&out, series);
    }
    if text.len() as u64 > LARGEST_ROI_XML {
        return Err("the file would be too large".into());
    }
    write_whole(path, text.as_bytes()).map_err(|e| e.kind().to_string())?;
    let rois = |n| count(n, "ROI", "ROIs");
    let mut said = format!(
        "{} exported to XML. The file has their names and comments, which can say something \
         about the patient.",
        rois(out.len())
    );
    if plain > 0 {
        said += &format!(
            " Of {} only the outline is in the file, of brushes the longest one: it has points, \
             but not the kind.",
            rois(plain)
        );
    }
    if held > MOST_VALUES {
        said += " The values of the pixels are too many and were left out.";
    }
    if lost > 0 {
        said += &format!(" {} left out: layers have no points.", rois(lost));
    }
    Ok(said)
}
