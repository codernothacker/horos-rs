//! Measures the ROIs of a Horos export again, with this crate and with the pixel rule
//! of Horos, and prints JSON for `tools/compare_horos_measures.py`.
//!
//! usage: measure_horos_export <export folder>

#[path = "../tests/common/horos_rule.rs"]
mod horos_rule;

use serde_json::{Value, json};
use std::{error::Error, fs, path::Path};
use viewer_roi::{Channel, Point, Roi, Shape, Spacing};
use viewer_types::{Frame, Pixels};

fn main() -> Result<(), Box<dyn Error>> {
    let folder = std::env::args_os()
        .nth(1)
        .ok_or("the export folder is missing")?;
    let folder = Path::new(&folder);
    let results: Value = serde_json::from_slice(&fs::read(folder.join("results.json"))?)?;
    let images = results["images"].as_array().ok_or("no images")?;
    let mut out = Vec::new();
    for image in images {
        let Some(rois) = image["rois"].as_array() else {
            continue;
        };
        let size = |key: &str| image[key].as_u64().and_then(|v| u32::try_from(v).ok());
        let (width, height) = size("width").zip(size("height")).ok_or("no size")?;
        let file = image["fImage"]["file"].as_str().ok_or("no pixels")?;
        let pixels: Vec<f32> = fs::read(folder.join(file))?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if pixels.len() as u64 != u64::from(width) * u64::from(height) {
            return Err("wrong number of pixels".into());
        }
        let frame = Frame {
            width,
            height,
            pixels: Pixels::Gray(pixels.clone().into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: Default::default(),
            voi_lut: None,
        };
        let step = |axis: &str| image["pixelSpacing"][axis].as_f64().unwrap_or(0.0);
        let spacing = Spacing::millimetres(step("x"), step("y")).unwrap_or(Spacing::PIXELS);
        for r in rois {
            let kind = r["type"].as_str().unwrap_or_default();
            let Some((roi, horos)) = read(kind, r) else {
                continue;
            };
            let ours = roi.statistics(&frame, Channel::Value);
            let rule: Vec<_> = horos
                .iter()
                .filter_map(|outline| horos_rule::runs(outline, width, height))
                .map(|runs| horos_rule::statistics(&runs, &pixels, width))
                .map(|(count, mean, sd, min, max)| {
                    json!({ "count": count, "mean": mean, "sd": sd, "min": min, "max": max })
                })
                .collect();
            out.push(json!({
                "index": image["index"],
                "type": kind,
                "area": roi.area(Spacing::PIXELS),
                "areaCalibrated": roi.area(spacing),
                "statistics": ours.ok().map(|s| json!({
                    "count": s.count, "mean": s.mean, "sd": s.sd, "min": s.min, "max": s.max,
                })),
                "horosOutlinePoints": horos[0].len(),
 "horosRule": rule,
            }));
        }
    }
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}

type Outline = Vec<[f64; 2]>;

/// The ROI in this crate's coordinates, and the outline that Horos fills: several where
/// its result may depend on rounding.
fn read(kind: &str, r: &Value) -> Option<(Roi, Vec<Outline>)> {
    let numbers = |v: &Value| {
        v.as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<Vec<_>>>()
    };
    let at = |[x, y]: [f64; 2]| Point::new(x - 0.5, y - 0.5);
    match kind {
        "rectangle" => {
            let [x, y, w, h] = numbers(&r["rect"])?.try_into().ok()?;
            let corners = [[x, y], [x, y + h], [x + w, y + h], [x + w, y]];
            let shape = Shape::Rect {
                a: at(corners[0]),
                b: at(corners[2]),
            };
            Some((Roi::new(shape), vec![corners.to_vec()]))
        }
        "oval" => {
            let centre = numbers(&r["centre"])?.try_into().ok()?;
            let radii: [f64; 2] = numbers(&r["radii"])?.try_into().ok()?;
            let shape = Shape::Oval {
                center: at(centre),
                rx: radii[0],
                ry: radii[1],
            };
            Some((Roi::new(shape), vec![horos_rule::oval(centre, radii)]))
        }
        "closedPolygon" | "closedPolygonNoSpline" => {
            let points = r["points"].as_array()?.iter();
            let points: Vec<[f64; 2]> = points
                .map(|p| numbers(p)?.try_into().ok())
                .collect::<Option<_>>()?;
            let mut roi = Roi::new(Shape::ClosedPolygon(
                points.iter().map(|p| at(*p)).collect(),
            ));
            roi.smooth = r["spline"].as_bool();
            let outline = if roi.smooth? {
                [[false, false], [true, false], [false, true], [true, true]]
                    .map(|below| horos_rule::smooth_closed(&points, below))
                    .to_vec()
            } else {
                vec![points]
            };
            Some((roi, outline))
        }
        _ => None,
    }
}
