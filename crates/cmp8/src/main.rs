//! `viewer-cmp8 <payload> <output>`: carries out the steps "phase8" of `session.json` with our
//! crates and writes them in the form of the plug-in for Horos. Local only.
//!
//! Positions in the session are those of Horos: a whole number is the corner of a pixel. Here it
//! is the middle of one, so half a pixel is taken off and put back.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use viewer_engine::{
    AdjustedSource, Adjustment, CancelToken, Channel, DicomSource, Edits, FrameSource, Gray,
    HandSpacing, Kernel, LoadedFrame, Region, SortBy, SortKey, Subtraction, Tint, ValueChange,
    ValuePlace, Work, edited, filtered, in_grey, less_series, sorted, subtracted, with_change,
};
use viewer_flight::{Flight, Key, Pose};
use viewer_library::{ImportOptions, Library, StudyQuery};
use viewer_roi::{Mask, Point, Roi, Shape, Spacing, missing_rois, volume_over_series};
use viewer_types::{FrameRef, Pixels, Window, dot};

const HALF: f64 = 0.5;

struct Out {
    dir: PathBuf,
    step: String,
    values: Vec<Value>,
}

impl Out {
    fn put(&mut self, name: impl Into<String>, value: Value) {
        self.values
            .push(json!({"name": name.into(), "value": value}));
    }

    fn pixels(&mut self, name: impl Into<String>, size: [u32; 2], pixels: &Pixels) {
        let file = format!("phase8/{}-{:03}.raw", self.step, self.values.len());
        let (bytes, format): (Vec<u8>, _) = match pixels {
            Pixels::Gray(v) => (v.iter().flat_map(|v| v.to_le_bytes()).collect(), "f32"),
            // Horos: alpha first.
            Pixels::Rgba8(v) => (
                v.as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|p| [p[3], p[0], p[1], p[2]])
                    .collect(),
                "argb8",
            ),
        };
        std::fs::write(self.dir.join(&file), bytes).unwrap();
        self.values
            .push(json!({"name": name.into(), "file": file, "width": size[0],
            "height": size[1], "format": format}));
    }
}

struct Series {
    frames: Vec<FrameRef>,
    names: Vec<String>,
    images: Vec<Arc<LoadedFrame>>,
}

impl Series {
    fn at(&self, name: &Value) -> usize {
        let name = name.as_str().unwrap();
        self.names.iter().position(|n| n == name).unwrap()
    }
    fn size(&self, i: usize) -> [u32; 2] {
        [self.images[i].frame.width, self.images[i].frame.height]
    }
    fn gray(&self, i: usize) -> Gray<'_> {
        let Pixels::Gray(values) = &self.images[i].frame.pixels else {
            panic!("not grey")
        };
        let size = self.size(i).map(|n| n as usize);
        Gray { size, values }
    }
    fn wanted(&self, step: &Value) -> Vec<usize> {
        match step["images"].as_array() {
            Some(names) => names.iter().map(|n| self.at(n)).collect(),
            None => (0..self.names.len()).collect(),
        }
    }
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list<const N: usize>(v: &Value) -> [f64; N] {
    let all: Vec<f64> = v.as_array().unwrap().iter().map(number).collect();
    all.try_into().unwrap()
}

fn roi(d: &Value) -> Roi {
    let point = |v: &Value| {
        let [x, y] = list(v);
        Point {
            x: x - HALF,
            y: y - HALF,
        }
    };
    let points = || -> Vec<Point> { d["points"].as_array().unwrap().iter().map(point).collect() };
    let shape = match d["type"].as_str().unwrap() {
        "line" => Shape::Length {
            a: points()[0],
            b: points()[1],
        },
        "rect" => {
            let [x, y, w, h] = list(&d["rect"]);
            Shape::Rect {
                a: point(&json!([x, y])),
                b: point(&json!([x + w, y + h])),
            }
        }
        "oval" => {
            let [x, y, rx, ry] = list(&d["rect"]);
            let center = point(&json!([x, y]));
            Shape::Oval { center, rx, ry }
        }
        "closed_polygon" => Shape::ClosedPolygon(points()),
        "mask" => {
            let n = |k: &str| d[k].as_i64().unwrap() as i32;
            let rows = d["rows"].as_array().unwrap().iter();
            let data = rows.flat_map(|r| r.as_str().unwrap().bytes().map(|b| b - b'0'));
            let (w, h) = (n("width") as u32, n("height") as u32);
            Shape::Brush(Mask::new(n("left"), n("top"), w, h, data.collect()).unwrap())
        }
        other => panic!("{other}"),
    };
    let mut roi = Roi::new(shape);
    roi.smooth = Some(d["smooth"].as_bool().unwrap_or(false));
    roi.name = d["name"].as_str().unwrap_or("a").into();
    roi
}

fn shape(roi: &Roi, spacing: Spacing) -> Value {
    let mut o = json!({"mark": roi.comments, "smooth": roi.smooth});
    let mm = |v: Option<f64>| {
        if spacing == Spacing::PIXELS {
            Value::Null
        } else {
            json!(v)
        }
    };
    if let Shape::Length { .. } = roi.shape {
        o["length_mm"] = mm(roi.length(spacing));
        o["length_pixels"] = json!(roi.length(Spacing::PIXELS));
        return o;
    }
    o["area_mm2"] = mm(roi.area(spacing));
    match &*roi.outline() {
        Shape::ClosedPolygon(p) | Shape::OpenPolygon(p) | Shape::Pencil(p) => {
            o["outline"] = p.iter().map(|p| json!([p.x + HALF, p.y + HALF])).collect();
        }
        Shape::Brush(m) => {
            let (x, y, w, _) = m.bounds();
            let row = |r: &[u8]| -> String {
                r.iter().map(|b| if *b == 0 { '0' } else { '1' }).collect()
            };
            o["left"] = json!(x);
            o["top"] = json!(y);
            o["rows"] = m.data().chunks_exact(w.max(1) as usize).map(row).collect();
        }
        Shape::Oval { center, rx, ry } => {
            // As many points as Horos.
            let at = |i: i32| {
                let (sin, cos) = (f64::from(i) * std::f64::consts::TAU / 200.0).sin_cos();
                json!([center.x + rx * cos + HALF, center.y + ry * sin + HALF])
            };
            o["outline"] = (0..200).map(at).collect();
        }
        Shape::Rect { a, b } => {
            let corners = [[a.x, a.y], [a.x, b.y], [b.x, b.y], [b.x, a.y]];
            o["outline"] = corners.iter().map(|p| json!(p.map(|v| v + HALF))).collect();
        }
        other => o["shape"] = json!(format!("{other:?}")),
    }
    o
}

fn channel(step: &Value) -> Channel {
    Channel::ALL[step["mode"].as_u64().unwrap() as usize]
}

/// As `set_values` and `region` of the app do it.
fn values(step: &Value, s: &Series, i: usize) -> Option<ValueChange> {
    let size = s.size(i);
    let which = step["which"].as_u64().unwrap();
    let rois = step["rois"].as_array().unwrap();
    let first = rois.first().map(|r| r["name"].clone());
    let on = rois.iter().filter(|r| s.at(&r["on"]) == i);
    let on = on.filter(|r| which == 1 || Some(&r["name"]) == first.as_ref());
    let mask = Mask::union(on.filter_map(|r| roi(r).mask(size[0], size[1])));
    let all = (0..i64::from(size[1])).flat_map(|y| (0..i64::from(size[0])).map(move |x| (x, y)));
    let inside: Vec<bool> = all.map(|(x, y)| mask.contains(x, y)).collect();
    let region = Region::of(size[0], &inside);
    let place = match step["outside"].as_bool().unwrap() {
        _ if which == 2 => ValuePlace::Everywhere,
        true if region.is_empty() => ValuePlace::Everywhere,
        true => ValuePlace::Outside(region.into()),
        false if region.is_empty() => return None,
        false => ValuePlace::Inside(region.into()),
    };
    let limit = |k: &str| step[k].as_f64().map(|v| v as f32);
    let work = Work::Set {
        value: number(&step["value"]) as f32,
        limits: [limit("min"), limit("max")],
    };
    Some(ValueChange { place, work })
}

fn carry_out(step: &Value, all: &BTreeMap<String, Series>, out: &mut Out) {
    let cancel = CancelToken::default();
    let s = &all[step["input"].as_str().unwrap()];
    match step["kind"].as_str().unwrap() {
        "filters" => {
            let mut known = Kernel::known();
            known.sort_by(|a, b| a.name.cmp(&b.name));
            for k in known {
                let mut line = vec![k.size as i32, k.normalization];
                line.extend(&k.matrix);
                out.put(format!("matrix/{}", k.name), json!(line));
                for i in s.wanted(step) {
                    let p = filtered(&s.images[i].frame, &k, &cancel).unwrap();
                    out.pixels(format!("{}/{}", k.name, s.names[i]), s.size(i), &p);
                }
            }
        }
        "mask" => {
            let mask = s.at(&step["mask"]);
            for shift in step["shifts"].as_array().unwrap() {
                let [x, y] = list(shift);
                out.put(format!("shift {x} {y}"), json!([x, y]));
                for part in step["parts"].as_array().unwrap() {
                    // Horos counts upwards.
                    let how = Subtraction {
                        part: number(part),
                        shift: [x, -y],
                    };
                    for i in s.wanted(step) {
                        let v = subtracted(s.gray(i), s.gray(mask), &how, &cancel).unwrap();
                        let name = format!("{x} {y} x {}/{}", how.part, s.names[i]);
                        out.pixels(name, s.size(i), &Pixels::Gray(v.into()));
                    }
                }
            }
        }
        "less" => {
            let b = &all[step["other"].as_str().unwrap()];
            let place = |s: &Series, i: usize| s.images[i].header.geometry.unwrap().origin[2];
            for i in s.wanted(step) {
                let j = (0..b.names.len())
                    .find(|j| place(b, *j) == place(s, i))
                    .unwrap();
                let v = less_series(s.gray(i).values, b.gray(j).values, None, &cancel).unwrap();
                out.pixels(s.names[i].clone(), s.size(i), &Pixels::Gray(v.into()));
            }
        }
        "grey" => {
            for i in s.wanted(step) {
                let image = in_grey(&s.images[i], channel(step));
                out.pixels(s.names[i].clone(), s.size(i), &image.frame.pixels);
            }
        }
        "colour" => {
            let [center, width] = list(&step["window"]);
            out.put("window", json!([center, width]));
            let window = Window { center, width };
            let channel = channel(step);
            let edits = Edits {
                tint: Some(Tint { channel, window }),
                ..Edits::default()
            };
            for i in s.wanted(step) {
                let image = edited(&s.images[i], None, &edits, &cancel).unwrap();
                out.pixels(s.names[i].clone(), s.size(i), &image.frame.pixels);
            }
        }
        "pixels" => {
            for i in s.wanted(step) {
                let change = values(step, s, i).map(|c| with_change(&[], c));
                let values: Arc<[ValueChange]> = change.unwrap_or_default().into();
                let source = AdjustedSource::new(DicomSource::new(false), move |_, _| Adjustment {
                    values: Arc::clone(&values),
                    ..Adjustment::default()
                });
                let image = source.decode(&s.frames[i], &cancel).unwrap();
                out.pixels(s.names[i].clone(), s.size(i), &image.frame.pixels);
            }
        }
        "missing" => {
            let rois = step["rois"].as_array().unwrap().iter();
            let rois: Vec<(usize, Roi)> = rois.map(|r| (s.at(&r["on"]), roi(r))).collect();
            let planes: Vec<_> = s
                .images
                .iter()
                .map(|i| i.header.geometry.unwrap())
                .collect();
            let normal = planes[0].normal();
            let positions: Vec<f64> = planes.iter().map(|p| dot(p.origin, normal)).collect();
            let given: Vec<(usize, &Roi)> = rois.iter().map(|(i, r)| (*i, r)).collect();
            let volume = |rois: &[(usize, &Roi)]| match volume_over_series(&planes, rois) {
                Ok(v) => json!(v.mm3),
                Err(e) => json!(e.to_string()),
            };
            out.put("volume before mm3", volume(&given));
            let made = missing_rois(&positions, &given, s.size(0));
            let mut with: Vec<(usize, &Roi)> = made.iter().map(|(i, r)| (*i, r)).collect();
            with.extend(given);
            with.sort_by_key(|r| r.0);
            out.put("volume after mm3", volume(&with));
            out.put("made", json!(made.len()));
            for (i, r) in with {
                let spacing = Spacing::of_plane(&planes[i]).unwrap();
                out.put(format!("roi/{}", s.names[i]), shape(r, spacing));
            }
        }
        "calibrate" => {
            let i = s.at(&step["image"]);
            let rois: Vec<Roi> = step["rois"].as_array().unwrap().iter().map(roi).collect();
            let before = Spacing::of_frame(&s.images[i].frame);
            out.put("spacing before", json!(before.pixel()));
            for (k, r) in rois.iter().enumerate() {
                out.put(format!("before/{k}"), shape(r, before));
            }
            let spacing = list(&step["spacing"]);
            let source = AdjustedSource::new(DicomSource::new(false), move |_, _| Adjustment {
                spacing: Some(HandSpacing {
                    spacing,
                    at_detector: false,
                }),
                ..Adjustment::default()
            });
            let image = source.decode(&s.frames[i], &cancel).unwrap();
            let after = Spacing::of_frame(&image.frame);
            out.put("spacing after", json!(after.pixel()));
            for (k, r) in rois.iter().enumerate() {
                out.put(format!("after/{k}"), shape(r, after));
                out.put(format!("drawn earlier/{k}"), shape(r, after));
            }
        }
        "order" => {
            let keys = s.images.iter().map(|i| SortKey::of(&i.header));
            let keys: Vec<SortKey> = keys.collect();
            let number = SortBy::InstanceNumber;
            let place = SortBy::SliceLocation;
            for (name, order) in [
                ("as opened", (0..keys.len()).collect()),
                ("instance up", sorted(&keys, number, false)),
                ("instance down", sorted(&keys, number, true)),
                ("location up", sorted(&keys, place, false)),
                ("location down", sorted(&keys, place, true)),
            ] {
                let names: Vec<&String> = order.iter().map(|i| &s.names[*i]).collect();
                out.put(name, json!(names));
                let back: Vec<&String> = names.into_iter().rev().collect();
                out.put(format!("{name}, flipped"), json!(back));
            }
        }
        "fly" => {
            let key = |c: &Value| {
                let (eye, focus): ([f64; 3], [f64; 3]) = (list(&c[0]), list(&c[1]));
                let direction = [0, 1, 2].map(|i| focus[i] - eye[i]);
                let pose = Pose {
                    at: eye,
                    direction,
                    up: list(&c[2]),
                    size: number(&c[3]),
                };
                Key { pose, state: () }
            };
            let flight = Flight {
                keys: step["cameras"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(key)
                    .collect(),
                smooth: step["smooth"].as_bool().unwrap(),
                closed: step["closed"].as_bool().unwrap(),
                frames: step["frames"].as_u64().unwrap() as u32,
            };
            out.put("images", json!(flight.count()));
            let keys: Vec<u32> = (0..flight.keys.len()).map(|k| flight.frame_of(k)).collect();
            out.put("images that are keys", json!(keys));
            for i in 0..flight.count() {
                let p = flight.pose(i).unwrap();
                let focus = [0, 1, 2].map(|k| p.at[k] + p.direction[k]);
                let camera = json!({"eye": p.at, "focus": focus, "up": p.up, "size": p.size});
                out.put(format!("camera/{i:03}"), camera);
            }
        }
        other => panic!("unknown step {other}"),
    }
}

/// The images in the order of our library, as a viewer opens them.
fn load(payload: &Path, work: &Path, session: &Value) -> BTreeMap<String, Series> {
    let library = Library::open(work).unwrap();
    let job = library.import(vec![payload.join("input")], ImportOptions::default());
    job.unwrap().wait().unwrap();
    let source = DicomSource::new(false);
    let mut all = BTreeMap::new();
    for study in library.studies(&StudyQuery::default()).unwrap().rows {
        for row in library.series(study.id).unwrap() {
            let entries = library.frame_entries(row.id).unwrap();
            let frames: Vec<FrameRef> = entries.into_iter().map(|e| e.source).collect();
            let cancel = CancelToken::default();
            let image = |f| Arc::new(source.decode(f, &cancel).unwrap());
            let images: Vec<_> = frames.iter().map(image).collect();
            let name = |(i, f): (&Arc<LoadedFrame>, &FrameRef)| {
                let uid = i.header.file.instance_uid.clone().unwrap();
                format!("{uid}#{}", f.frame)
            };
            let names: Vec<String> = images.iter().zip(&frames).map(name).collect();
            let uid = images[0].header.file.series_uid.clone().unwrap();
            let inputs = session["inputs"].as_object().unwrap();
            let key = inputs.iter().find(|i| i.1["series_uid"] == uid.as_str());
            let key = key.expect("a series that is not in the session").0.clone();
            let count = inputs[&key]["images"].as_u64().unwrap();
            assert_eq!(count, images.len() as u64, "{key}");
            let series = Series {
                frames,
                names,
                images,
            };
            assert!(
                all.insert(key, series).is_none(),
                "a series came in two parts"
            );
        }
    }
    assert_eq!(all.len(), session["inputs"].as_object().unwrap().len());
    all
}

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [payload, target] = &args[..] else {
        panic!("viewer-cmp8 <payload> <output>")
    };
    let text = std::fs::read(payload.join("session.json")).unwrap();
    let session: Value = serde_json::from_slice(&text).unwrap();
    std::fs::create_dir_all(target.join("phase8")).unwrap();
    let work = target.join("library");
    let all = load(payload, &work, &session);
    for step in session["phase8"].as_array().unwrap() {
        let (kind, id) = (step["kind"].as_str().unwrap(), step["id"].as_str().unwrap());
        let mut out = Out {
            dir: target.clone(),
            step: format!("{kind}_{id}"),
            values: Vec::new(),
        };
        carry_out(step, &all, &mut out);
        let text = json!({"kind": kind, "id": id, "values": out.values});
        let file = target.join(format!("phase8/{}.json", out.step));
        std::fs::write(file, serde_json::to_vec_pretty(&text).unwrap()).unwrap();
    }
    println!(
        "{} steps written to {}",
        session["phase8"].as_array().unwrap().len(),
        target.display()
    );
}
