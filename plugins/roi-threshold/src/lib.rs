//! An ROI tool: what of an ROI is between two values.

use viewer_plugin_guest::{Cell, Column, Input, Mask, NewRoi, Output, Shape, Table, fail, plugin};

plugin!(measure);

fn measure(input: Input) {
    let Some(current) = input.current else {
        fail("There is no image.")
    };
    let usable = input.rois.iter().enumerate();
    let usable = usable.filter(|(_, r)| r.image == current && r.area);
    // The selected one comes first.
    let Some((n, roi)) = usable.min_by_key(|(_, r)| !r.selected) else {
        fail("Draw an ROI with an area on this image first, such as an oval.")
    };
    let (low, high) = (input.number("low"), input.number("high"));
    if low > high {
        fail("The lower limit is above the upper one.");
    }
    let image = &input.images[current];
    let (values, inside) = (input.frame(current), input.mask(n));
    let found = |(v, inside): (&f32, &u8)| {
        let v = f64::from(*v);
        *inside != 0 && v >= low && v <= high
    };
    let found: Vec<bool> = values.iter().zip(&inside).map(found).collect();
    let all = inside.iter().filter(|i| **i != 0).count();
    let chosen = values.iter().zip(&found).filter(|(_, f)| **f);
    let chosen: Vec<f64> = chosen.map(|(v, _)| f64::from(*v)).collect();

    let count = chosen.len() as f64;
    let some = |v: f64| {
        if chosen.is_empty() {
            Cell::Empty
        } else {
            Cell::Number(v)
        }
    };
    let mean = chosen.iter().sum::<f64>() / count;
    let squares: f64 = chosen.iter().map(|v| (v - mean) * (v - mean)).sum();
    let area = image.spacing.map(|[x, y]| x * y * count);
    let columns = vec![
        Column::new("ROI", "", 0),
        Column::new("Pixels", "", 0),
        Column::new("Of the ROI", "%", 1),
        Column::new("Area", "mm\u{b2}", 1),
        Column::new("Mean", &image.unit, 1),
        Column::new("SD", &image.unit, 1),
        Column::new("Min", &image.unit, 1),
        Column::new("Max", &image.unit, 1),
    ];
    let row = vec![
        Cell::Text(roi.name.clone()),
        Cell::Number(count),
        Cell::Number(100.0 * count / all.max(1) as f64),
        area.into(),
        some(mean),
        // Of a sample, as the program has it for an ROI.
        (count > 1.0)
            .then(|| (squares / (count - 1.0)).sqrt())
            .into(),
        some(chosen.iter().copied().fold(f64::INFINITY, f64::min)),
        some(chosen.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
    ];
    let mask = Mask::of(image, &found).filter(|_| input.switch("mark"));
    let brush = mask.map(|mask| NewRoi {
        image: current,
        name: format!("{low} to {high} {}", image.unit).trim().into(),
        comment: String::new(),
        shape: Shape::Mask(mask),
    });
    Output {
        rois: brush.into_iter().collect(),
        table: Some(Table {
            title: format!("Pixels from {low} to {high} {}", image.unit)
                .trim()
                .into(),
            columns,
            rows: vec![row],
        }),
        message: None,
    }
    .give();
}
