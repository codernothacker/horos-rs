//! Lists the values of Horos 4.0.1 and of this program for the same ROIs, side by side.
//! The files it needs exist on one computer only: see `tests/common/session.rs`.
//!
//! VIEWER_HOROS_SESSION=... VIEWER_CORPUS=... \
//!   cargo run -p viewer-roi-store --example measure_horos_session

#[path = "../../roi/tests/common/horos_rule.rs"]
#[allow(dead_code)]
mod horos_rule;
#[path = "../tests/common/session.rs"]
mod session;

use session::*;
use viewer_roi::horos::decode_rois;
use viewer_roi::{Channel, Point, Shape};

fn main() {
    let session = Session::from_env().expect("set VIEWER_HOROS_SESSION and VIEWER_CORPUS");
    println!("roi | value | Horos | ours | difference | imitated Horos");
    for (task, path) in TASKS {
        let images = session.images(path);
        for noted in session.notes(task) {
            let archive = session.file(&format!("{}.roi", noted.id));
            let archived = decode_rois(&archive).unwrap().remove(0).unwrap();
            let Ok(roi) = archived.to_roi() else {
                println!("{} | not supported: {:?}", noted.id, archived.kind);
                continue;
            };
            let file = &images[&noted.uid];
            let frame = file.decode_frame(0).unwrap();
            let (spacing, cm) = spacing(file, &frame);
            let data = &noted.json["dataString"];
            let line = |name: &str, horos: Option<f64>, ours: Option<f64>, rule: Option<f64>| {
                if horos.is_none() && ours.is_none() {
                    return;
                }
                let show = |v: Option<f64>| v.map_or("-".into(), |v| format!("{v:.5}"));
                let difference = horos.zip(ours).map(|(h, o)| o - h);
                let (id, h, o) = (&noted.id, show(horos), show(ours));
                println!(
                    "{id} | {name} | {h} | {o} | {} | {}",
                    show(difference),
                    show(rule)
                );
            };
            let outline = outline(&noted.json, &archived);
            let on = |p: &[[f64; 2]]| p.iter().map(|p| Point::new(p[0], p[1])).collect::<Vec<_>>();
            let polygon = outline.as_ref().map(|o| Shape::ClosedPolygon(on(o)));
            let area = data["AreaCM2"].as_f64().or(data["AreaPIX2"].as_f64());
            let is_cobb = matches!(roi.shape, Shape::Cobb { .. });
            line(
                "area",
                area.filter(|_| !is_cobb),
                roi.area(spacing).map(|a| a * cm * cm),
                polygon
                    .as_ref()
                    .and_then(|p| viewer_roi::area(p, spacing))
                    .map(|a| a * cm * cm),
            );
            let length = roi.length(spacing).or_else(|| roi.perimeter(spacing));
            let points = &noted.json["points_pixel"];
            let control = points
                .as_array()
                .filter(|p| p.len() > 1)
                .map(|_| on(&pairs(points)));
            let control = control.and_then(|p| match roi.shape {
                Shape::OpenPolygon(_) => viewer_roi::length(&Shape::OpenPolygon(p), spacing),
                _ => viewer_roi::perimeter(&Shape::ClosedPolygon(p), spacing),
            });
            line(
                "length",
                data["Length"].as_f64().filter(|_| !is_cobb),
                length.map(|l| l * cm),
                control.map(|l| l * cm),
            );
            let shown = noted.json["text_on_screen"][4].as_str();
            if let Some(shown) = shown.and_then(|s| s.strip_prefix("Length: ")) {
                let shown = shown.split(' ').next().and_then(|n| n.parse().ok());
                let drawn = outline.as_ref().and_then(|o| match roi.shape {
                    Shape::OpenPolygon(_) => {
                        viewer_roi::length(&Shape::OpenPolygon(on(o)), spacing)
                    }
                    _ => viewer_roi::perimeter(&Shape::ClosedPolygon(on(o)), spacing),
                });
                line(
                    "length on screen",
                    shown,
                    length.map(|l| l * cm),
                    drawn.map(|l| l * cm),
                );
            }
            let angle = viewer_roi::angle_degrees(&roi.shape, spacing);
            let shown = noted.json["text_on_screen"][1].as_str().unwrap_or_default();
            let shown = shown
                .strip_prefix("Angle: ")
                .and_then(|s| s.split('°').next()?.parse().ok());
            line("angle", data["Angle"].as_f64().or(shown), angle, None);
            let horos = &noted.json["computeROI"];
            let get = |k: &str| horos[k].as_f64();
            if let (Some(mean), Ok(ours)) = (get("mean"), roi.statistics(&frame, Channel::Value)) {
                let rule = outline.as_ref().map(|o| horos_statistics(o, &frame));
                let count = get("total").map(|t| (t / mean).round());
                line(
                    "pixels",
                    count,
                    Some(ours.count as f64),
                    rule.map(|r| r.0 as f64),
                );
                line(
                    "mean",
                    Some(mean),
                    Some(ours.mean),
                    rule.map(|r| r.1.into()),
                );
                line("sd", get("dev"), ours.sd, rule.map(|r| r.2.into()));
                line("min", get("min"), Some(ours.min), rule.map(|r| r.3.into()));
                line("max", get("max"), Some(ours.max), rule.map(|r| r.4.into()));
                let total = rule.map(|r| r.0 as f64 * f64::from(r.1));
                line("total", get("total"), Some(ours.sum), total);
            }
        }
    }
}
