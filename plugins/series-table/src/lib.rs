//! A plug-in for the database: a table over all series of a study.

use viewer_plugin_guest::{Cell, Column, Image, Input, Output, Table, plugin, progress};

plugin!(table);

fn table(input: Input) {
    let values = input.switch("values");
    let mut columns = vec![
        Column::new("Series", "", 0),
        Column::new("Modality", "", 0),
        Column::new("Description", "", 0),
        Column::new("Images", "", 0),
        Column::new("Columns", "", 0),
        Column::new("Rows", "", 0),
        Column::new("Pixel", "mm", 3),
        Column::new("Covers", "mm", 1),
    ];
    if values {
        columns.extend(["Min", "Mean", "Max"].map(|n| Column::new(n, "", 1)));
    }
    let mut rows = Vec::new();
    for (n, series) in input.series.iter().enumerate() {
        let places = 0..input.images.len();
        let places: Vec<usize> = places.filter(|i| input.images[*i].series == n).collect();
        let Some(middle) = places.get(places.len() / 2).copied() else {
            continue;
        };
        let image = &input.images[middle];
        let mut row = vec![
            series.number.into(),
            Cell::Text(series.modality.clone()),
            Cell::Text(series.description.clone()),
            Cell::Number(places.len() as f64),
            Cell::Number(image.columns.into()),
            Cell::Number(image.rows.into()),
            image.spacing.map(|s| s[0]).into(),
            covers(places.iter().map(|i| &input.images[*i])).into(),
        ];
        if values && !image.colour {
            let frame = input.frame(middle);
            let all = frame.iter().map(|v| f64::from(*v));
            row.push(Cell::Number(all.clone().fold(f64::INFINITY, f64::min)));
            row.push(Cell::Number(all.clone().sum::<f64>() / frame.len() as f64));
            row.push(Cell::Number(all.fold(f64::NEG_INFINITY, f64::max)));
        }
        row.resize(columns.len(), Cell::Empty);
        rows.push(row);
        progress((n + 1) as f64 / input.series.len() as f64);
    }
    Output {
        table: Some(Table {
            title: "Series of this study".into(),
            columns,
            rows,
        }),
        ..Default::default()
    }
    .give();
}

/// From the centre of the first image to that of the last one, across them. `None` when they
/// are not parallel or say nothing about their place.
fn covers<'a>(images: impl Iterator<Item = &'a Image>) -> Option<f64> {
    let mut normal = None;
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for image in images {
        let d = image.directions.as_ref()?;
        let (c, r) = (d.columns, d.rows);
        let its = [
            c[1] * r[2] - c[2] * r[1],
            c[2] * r[0] - c[0] * r[2],
            c[0] * r[1] - c[1] * r[0],
        ];
        let first = *normal.get_or_insert(its);
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        if dot(first, its) < 0.999 {
            return None;
        }
        let at = dot(image.position?, first);
        (low, high) = (low.min(at), high.max(at));
    }
    (high > low).then_some(high - low)
}
