//! The curved picture and cross sections as derived images, see [`crate::mpr::save`].

use super::curve::{Curve, sentence};
use super::draw::marks;
use super::work::{Kind, Trouble, make};
use crate::made::Made;
use crate::mpr::save::{Content, Flat, Order};
use crate::mpr::scene::Scene;
use std::sync::atomic::{AtomicBool, Ordering};
use viewer_cpr::CrossSection;

/// As the picture is on the screen, with pixels that are not larger than those of the volume.
pub fn curved(scene: &Scene, curve: &Curve) -> Result<Order, String> {
    let volume = scene.base.volume.as_ref();
    let volume = volume.ok_or("the images are not there yet")?;
    let extent = curve.extent().map_err(|e| e.to_string())?;
    let finest = volume.grid().smallest_voxel_side();
    let wanted = curve.order(volume, finest, extent);
    let wanted = wanted.ok_or("there is no path")?;
    let shape = wanted.shape;
    let bent = Box::new(move |stop: &AtomicBool| {
        let stopped = || stop.load(Ordering::Acquire);
        let made = make(&wanted, false, None, &stopped).map_err(|e| match e {
            Trouble::Cancelled => "it was cancelled".to_owned(),
            Trouble::Refused(e) => e,
            Trouble::Gpu(e) => e.to_string(),
        })?;
        let (size, mut values) = (made.sheet.size, made.values);
        // On the screen these parts are marked. Here nobody could tell them from tissue.
        for part in made.outside.iter().chain(&made.folded) {
            let within = |[low, high]: [f64; 2], size: u32| {
                let first = (low + 0.5).round().max(0.0) as usize;
                first..((high + 0.5).round().max(0.0) as usize).min(size as usize)
            };
            for row in within(part.rows, size[1]) {
                for column in within(part.columns, size[0]) {
                    values[row * size[0] as usize + column] = f32::NAN;
                }
            }
        }
        Ok((size, values))
    });
    let kind = match shape.kind {
        Kind::Straightened => "straightened",
        Kind::Stretched => "stretched",
    };
    let mut title = format!("Curved MPR {kind}");
    if shape.slab.thickness > 0.0 {
        let mode = crate::mpr::draw::mode_name(shape.slab.mode);
        title += &format!(", {mode} {:.1} mm", shape.slab.thickness);
    }
    let order = scene.order(Content::Bent(bent), title);
    let mut order = order.ok_or("the images are not there yet")?;
    order.image_type = "DERIVED\\SECONDARY\\CURVED MPR";
    order.derivation = ["113073", "Curved multiplanar reformatting"];
    order.marks.extend(about(scene, curve));
    if shape.slab.thickness > 0.0 {
        order.marks.push(format!(
            "Slab: {}, {:.1} mm, {} even samples for each pixel",
            crate::mpr::draw::mode_name(shape.slab.mode),
            shape.slab.thickness,
            viewer_cpr::slab_samples(volume.grid(), shape.slab.thickness, false),
        ));
    }
    let black = "Black parts are outside the volume, or there the path bends too much";
    order.marks.push(black.into());
    Ok(order)
}

/// What the window says about the path and the volume.
fn about(scene: &Scene, curve: &Curve) -> Vec<String> {
    let marks = marks(scene, curve).into_iter();
    // Of colours, stripes, scales and drafts that are only on the screen. What repeats tissue is
    // black here.
    let screen = |m: &String| m.starts_with("Blue") || m.contains("striped") || m == "Draft";
    let all = marks.filter(|m| !screen(m));
    all.map(|m| sentence(&m.replace(" and along the green scale", "")))
        .collect()
}

/// The curved view as it is on the screen, for paper and e-mail.
pub fn curved_picture(scene: &Scene, curve: &Curve) -> Result<Made, String> {
    let order = curved(scene, curve)?;
    Ok(picture(scene, order, "Curved MPR"))
}

/// The cross sections in sight, for paper and e-mail.
pub fn sections_picture(scene: &Scene, curve: &Curve) -> Result<Made, String> {
    let order = sections(scene, curve, &curve.sections())?;
    Ok(picture(scene, order, "Cross sections of a path"))
}

fn picture(scene: &Scene, mut order: Order, title: &str) -> Made {
    order.marks.extend(scene.about_colours());
    Made::of_planes(title.into(), vec![(order, Vec::new())])
}

/// Positions along the whole path, as far apart as the cross sections on the screen.
pub fn along(curve: &Curve) -> Vec<Option<f64>> {
    let (length, apart) = (curve.length_mm(), curve.apart_mm);
    if curve.path.is_none() || apart.is_nan() || apart <= 0.0 {
        return Vec::new();
    }
    let count = (length / apart + 1e-6).floor() as usize + 1;
    (0..count).map(|i| Some(i as f64 * apart)).collect()
}

/// Cross sections at these positions, each at its place in the patient.
pub fn sections(scene: &Scene, curve: &Curve, at: &[Option<f64>]) -> Result<Order, String> {
    let volume = scene.base.volume.as_ref();
    let volume = volume.ok_or("the images are not there yet")?;
    let path = curve.path.as_ref().ok_or("there is no path")?;
    let pixel = volume
        .grid()
        .smallest_voxel_side()
        .max(curve.field_mm / 1024.0);
    let side = (curve.field_mm / pixel).round().max(1.0) as u32;
    let mut all = Vec::new();
    for arc in at.iter().flatten() {
        let section = CrossSection::new(path, *arc, curve.shape.turn, [side; 2], pixel);
        let section = section.map_err(|e| e.to_string())?;
        all.push(Flat {
            plane: section.plane,
            size: section.size,
        });
    }
    if all.is_empty() {
        return Err("no cross section is on the path".into());
    }
    let title = "Cross sections of a path".to_owned();
    let order = scene.order(Content::Flat(all, None), title);
    let mut order = order.ok_or("the images are not there yet")?;
    order.marks.extend(about(scene, curve));
    Ok(order)
}
