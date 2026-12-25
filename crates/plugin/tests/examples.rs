//! The plug-ins in `plugins`, built and compared with values from another way to compute them.

#[path = "common/build.rs"]
mod build;

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use viewer_plugin::{
    Cell, Control, Ended, ImageInfo, Images, Input, Job, Limits, Output, Package, RoiInfo,
    SeriesInfo, Value, run,
};
use viewer_roi::{Mask, Point, Roi, Shape};
use viewer_types::PlaneGeometry;

const COLUMNS: usize = 37;
const ROWS: usize = 23;

/// One after the other: on a new machine the first one installs the toolchain of `plugins`, and
/// several rustup at the same time disturb each other.
static BUILDS: Mutex<()> = Mutex::new(());

fn package(name: &str) -> Package {
    // Also after another test has failed in here.
    let _one = BUILDS.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    Package::read(&build::build(&folder.join(name)).unwrap()).unwrap()
}

struct Made {
    images: Vec<Arc<[f32]>>,
    masks: Vec<Vec<u8>>,
    written: Mutex<Vec<Option<Vec<f32>>>>,
}

impl Images for Made {
    fn read(&self, image: usize) -> Result<Arc<[f32]>, String> {
        Ok(Arc::clone(&self.images[image]))
    }

    fn mask(&self, roi: usize) -> Option<Vec<u8>> {
        self.masks.get(roi).cloned()
    }

    fn write(&self, image: usize, values: Vec<f32>) -> Result<(), String> {
        self.written.lock().unwrap()[image] = Some(values);
        Ok(())
    }
}

/// Values like those of a CT, from a simple generator of random numbers.
fn images(count: usize, size: usize) -> Vec<Arc<[f32]>> {
    let mut x = 7u32;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x % 4000) as f32 - 1000.0
    };
    (0..count)
        .map(|_| (0..size).map(|_| next()).collect())
        .collect()
}

fn made(count: usize, masks: Vec<Vec<u8>>) -> Arc<Made> {
    Arc::new(Made {
        images: images(count, COLUMNS * ROWS),
        masks,
        written: Mutex::new(vec![None; count]),
    })
}

fn input(count: usize) -> Input {
    let image = |n: usize| {
        let mut image = ImageInfo {
            columns: COLUMNS as u32,
            rows: ROWS as u32,
            unit: "HU".into(),
            ..Default::default()
        };
        let plane = PlaneGeometry {
            origin: [0.0, 0.0, 2.5 * n as f64],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 0.5,
            row_spacing: 0.8,
        };
        image.place(Some(plane), None);
        image
    };
    Input {
        images: (0..count).map(image).collect(),
        series: vec![SeriesInfo {
            number: Some(3),
            modality: "CT".into(),
            description: "Axial".into(),
            images: count,
        }],
        current: Some(1),
        write: [0, count],
        ..Default::default()
    }
}

fn go(package: &Package, input: Input, images: &Arc<Made>) -> Result<Output, Ended> {
    let job = Job {
        manifest: Arc::new(package.manifest.clone()),
        input,
        images: images.clone(),
        limits: Limits {
            seconds: 100,
            threads: 4,
        },
    };
    run(&package.module, job, &Arc::default())
}

#[test]
fn the_median_is_the_middle_of_the_sorted_neighbours() {
    let package = package("median-filter");
    for radius in [1isize, 2, 3] {
        let images = made(9, Vec::new());
        let mut input = input(9);
        let value = Value::Number(radius as f64);
        input.parameters.insert("radius".into(), value);
        go(&package, input, &images).unwrap();
        for (n, out) in images.written.lock().unwrap().iter().enumerate() {
            let out = out.as_ref().unwrap();
            for (at, v) in out.iter().enumerate() {
                let (x, y) = ((at % COLUMNS) as isize, (at / COLUMNS) as isize);
                let mut around = Vec::new();
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let x = (x + dx).clamp(0, COLUMNS as isize - 1) as usize;
                        let y = (y + dy).clamp(0, ROWS as isize - 1) as usize;
                        around.push(images.images[n][y * COLUMNS + x]);
                    }
                }
                around.sort_by(f32::total_cmp);
                assert_eq!(
                    *v,
                    around[around.len() / 2],
                    "image {n}, {x} {y}, radius {radius}"
                );
            }
        }
    }
}

/// Only one image is wanted for a preview.
#[test]
fn a_preview_writes_only_its_image() {
    let package = package("median-filter");
    let images = made(5, Vec::new());
    let mut input = input(5);
    (input.preview, input.write) = (true, [3, 4]);
    go(&package, input, &images).unwrap();
    let written = images.written.lock().unwrap();
    let there: Vec<bool> = written.iter().map(Option::is_some).collect();
    assert_eq!(there, [false, false, false, true, false]);
}

#[test]
fn the_threshold_counts_what_is_in_the_roi() {
    let package = package("roi-threshold");
    let shape = Shape::Oval {
        center: Point::new(15.0, 10.0),
        rx: 9.5,
        ry: 7.25,
    };
    let mask = Roi::new(shape).mask(COLUMNS as u32, ROWS as u32).unwrap();
    let at = |n: usize| ((n % COLUMNS) as i64, (n / COLUMNS) as i64);
    let bytes: Vec<u8> = (0..COLUMNS * ROWS)
        .map(|n| u8::from(mask.contains(at(n).0, at(n).1)))
        .collect();
    let images = made(3, vec![vec![1; COLUMNS * ROWS], bytes]);
    let mut input = input(3);
    let roi = |selected, name: &str| RoiInfo {
        image: 1,
        name: name.into(),
        kind: "oval",
        selected,
        area: true,
        points: Vec::new(),
    };
    input.rois = vec![roi(false, "All"), roi(true, "Liver")];
    let limits = [("low", 0.0), ("high", 1500.5)];
    let limits = limits.map(|(id, v)| (id.to_owned(), Value::Number(v)));
    input.parameters.extend(limits);
    let out = go(&package, input.clone(), &images).unwrap();

    // The equation of the ellipse and a plain sum over the pixels.
    let inside = |n: &usize| {
        let (x, y) = (at(*n).0 as f64, at(*n).1 as f64);
        ((x - 15.0) / 9.5).powi(2) + ((y - 10.0) / 7.25).powi(2) <= 1.0
    };
    let all: Vec<usize> = (0..COLUMNS * ROWS).filter(inside).collect();
    let value = |n: &usize| f64::from(images.images[1][*n]);
    let found = all.iter().filter(|n| (0.0..=1500.5).contains(&value(n)));
    let found: Vec<usize> = found.copied().collect();
    assert!(found.len() > 20 && found.len() < all.len() - 20);
    let count = found.len() as f64;
    let mean = found.iter().map(value).sum::<f64>() / count;
    // The mean of the squares less the square of the mean, which the plug-in does not use.
    let squares = found.iter().map(|n| value(n).powi(2)).sum::<f64>() / count;
    let sd = ((squares - mean * mean) * count / (count - 1.0)).sqrt();

    let table = out.table.unwrap();
    assert_eq!(table.rows[0][0], Cell::Text("Liver".into()));
    let numbers = [
        count,
        100.0 * count / all.len() as f64,
        count * 0.5 * 0.8,
        mean,
        sd,
        found.iter().map(value).fold(f64::MAX, f64::min),
        found.iter().map(value).fold(f64::MIN, f64::max),
    ];
    for (n, wanted) in numbers.into_iter().enumerate() {
        let Cell::Number(v) = table.rows[0][n + 1] else {
            panic!("{n}")
        };
        assert!(
            (v - wanted).abs() < 1e-6 * wanted.abs().max(1.0),
            "{n}: {v} {wanted}"
        );
    }
    assert_eq!(table.heading(4), "Mean (HU)");
    let Shape::Brush(brush) = &out.rois[0].roi.shape else {
        panic!("no brush")
    };
    let marked = |brush: &Mask, n: usize| brush.contains(at(n).0, at(n).1);
    let marked: Vec<usize> = (0..COLUMNS * ROWS).filter(|n| marked(brush, *n)).collect();
    assert_eq!(marked, found);
    assert_eq!(
        (out.rois[0].image, out.rois[0].roi.name.as_str()),
        (1, "0 to 1500.5 HU")
    );

    input.current = Some(0);
    let e = go(&package, input, &images).unwrap_err().to_string();
    assert!(e.contains("Draw an ROI"), "{e}");
}

#[test]
fn the_table_has_a_row_for_each_series() {
    let package = package("series-table");
    let images = made(5, Vec::new());
    let mut input = input(5);
    input.images[4].series = 1;
    input.images[4].colour = true;
    input.series.push(SeriesInfo {
        modality: "US".into(),
        ..Default::default()
    });
    let table = go(&package, input, &images).unwrap().table.unwrap();
    assert_eq!(table.rows.len(), 2);
    let middle = &images.images[2];
    let mean = middle.iter().map(|v| f64::from(*v)).sum::<f64>() / middle.len() as f64;
    let row: Vec<String> = (0..11).map(|c| table.text(0, c)).collect();
    let max = middle.iter().copied().fold(f32::MIN, f32::max);
    let min = middle.iter().copied().fold(f32::MAX, f32::min);
    assert_eq!(
        row,
        [
            "3",
            "CT",
            "Axial",
            "4",
            "37",
            "23",
            "0.500",
            "7.5",
            &format!("{min:.1}"),
            &format!("{mean:.1}"),
            &format!("{max:.1}"),
        ]
    );
    assert_eq!(table.rows[1][8..], [Cell::Empty, Cell::Empty, Cell::Empty]);
    assert_eq!(table.rows[1][0], Cell::Empty);
}

/// `cargo test --release -p viewer-plugin --test examples -- --ignored --nocapture`
#[test]
#[ignore = "takes long without optimisation, and only measures"]
fn time_for_a_large_series() {
    let package = package("median-filter");
    let four = images(4, 512 * 512);
    let images = (0..300).map(|n| Arc::clone(&four[n % 4])).collect();
    for radius in [1.0, 2.0] {
        let made = Arc::new(Made {
            images: Vec::clone(&images),
            masks: Vec::new(),
            written: Mutex::new(vec![None; 300]),
        });
        let image = ImageInfo {
            columns: 512,
            rows: 512,
            ..Default::default()
        };
        let mut input = Input {
            images: vec![image; 300],
            write: [0, 300],
            ..Default::default()
        };
        input
            .parameters
            .insert("radius".into(), Value::Number(radius));
        let threads = std::thread::available_parallelism().unwrap().get();
        let job = Job {
            manifest: Arc::new(package.manifest.clone()),
            input,
            images: made,
            limits: Limits {
                seconds: 1000,
                threads,
            },
        };
        let begun = std::time::Instant::now();
        run(&package.module, job, &Arc::new(Control::default())).unwrap();
        println!("radius {radius}, {threads} threads: {:?}", begun.elapsed());
    }
}
