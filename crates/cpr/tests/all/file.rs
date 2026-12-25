//! Path files. The texts are written here by hand, as another program would write them.

use viewer_cpr::*;

fn images(study: &str, series: &[&str], space: Option<&str>) -> Images {
    Images {
        study: Some(study.into()),
        series: series.iter().map(|s| (*s).into()).collect(),
        frame_of_reference: space.map(Into::into),
    }
}

fn here() -> Images {
    images("1.2.1", &["1.2.1.1"], Some("1.2.9"))
}

const GOOD: &str = r#"{"format": "curved MPR path", "version": 1, "study": "1.2.1",
    "series": ["1.2.1.1"], "frame_of_reference": "1.2.9",
    "points": [[0, 0, 0], [30, 40, 0], [30, 40, 25.5]], "across": [0, 0, 1],
    "turn": 0.5, "slab_mm": 10, "apart_mm": 7.5, "unchecked": true}"#;

fn wanted() -> SavedPath {
    SavedPath {
        points: vec![[0.0; 3], [30.0, 40.0, 0.0], [30.0, 40.0, 25.5]],
        across: Some([0.0, 0.0, 1.0]),
        turn: 0.5,
        slab_mm: 10.0,
        apart_mm: 7.5,
        unchecked: true,
    }
}

fn error(text: &str) -> FileError {
    read_path(text.as_bytes(), &here()).unwrap_err()
}

#[test]
fn a_file_has_the_path_and_says_where_it_belongs() {
    assert_eq!(
        read_path(GOOD.as_bytes(), &here()).unwrap(),
        (wanted(), Fit::Same)
    );
    let written = write_path(&wanted(), &here()).unwrap();
    assert_eq!(read_path(&written, &here()).unwrap().0, wanted());
    // The largest path there can be is still read.
    let points = (0..MAX_POINTS).map(|i| {
        let t = i as f64 / 7.0;
        [
            -1_234.567_890_123 - t,
            2_345.678_901_234 * (t / 900.0).cos(),
            t / 3.0,
        ]
    });
    let long = SavedPath {
        points: points.collect(),
        ..wanted()
    };
    let written = write_path(&long, &here()).unwrap();
    assert!((written.len() as u64) < MAX_FILE_BYTES, "{}", written.len());
    let again = read_path(&written, &here()).unwrap().0;
    assert_eq!(again.points.len(), MAX_POINTS);
    for (a, b) in again.points.iter().zip(&long.points) {
        assert!((0..3).all(|i| (a[i] - b[i]).abs() < 1e-9));
    }
}

#[test]
fn a_path_fits_only_the_space_in_which_it_was_made() {
    let read = |images: &Images| read_path(GOOD.as_bytes(), images).map(|r| r.1);
    let space = Some("1.2.9");
    assert_eq!(
        read(&images("1.2.1", &["7", "1.2.1.1"], space)),
        Ok(Fit::Same)
    );
    let other = images("1.2.1", &["1.2.1.2"], space);
    assert_eq!(read(&other), Ok(Fit::SameSpace));
    for wrong in [
        // Another study, even when it says that its space is the same.
        images("1.2.2", &["1.2.2.1"], space),
        images("1.2.1", &["1.2.1.2"], Some("1.2.8")),
        images("1.2.1", &["1.2.1.2"], None),
        // A part of the series in another space.
        images("1.2.1", &["1.2.1.1"], Some("1.2.8")),
        Images {
            study: None,
            ..other
        },
    ] {
        assert_eq!(read(&wrong), Err(FileError::OtherImages), "{wrong:?}");
    }
    // Two series without a Frame of Reference have nothing in common.
    let unknown = GOOD.replace("\"1.2.9\"", "null");
    let read = |series| read_path(unknown.as_bytes(), &images("1.2.1", &[series], None));
    assert_eq!(read("1.2.1.1").unwrap().1, Fit::Same);
    assert_eq!(read("1.2.1.2").unwrap_err(), FileError::OtherImages);
}

#[test]
fn damaged_and_strange_files_are_refused() {
    use FileError::{NotAPath, TooLarge, TooNew};
    let with = |a: &str, b: &str| {
        assert!(GOOD.contains(a), "{a}");
        error(&GOOD.replace(a, b))
    };
    let points = "[[0, 0, 0], [30, 40, 0], [30, 40, 25.5]]";
    assert_eq!(error(""), NotAPath);
    assert_eq!(error("{}"), NotAPath);
    assert_eq!(error("bplist00"), NotAPath);
    assert_eq!(error(&"[".repeat(200_000)), NotAPath);
    assert_eq!(error(&" ".repeat(300_000)), TooLarge);
    assert_eq!(with("curved MPR path", "path"), NotAPath);
    assert_eq!(with("\"version\": 1", "\"version\": 2"), TooNew);
    assert_eq!(with("\"version\": 1", "\"version\": 0"), NotAPath);
    assert_eq!(with("\"version\": 1", "\"version\": -1"), NotAPath);
    assert_eq!(with("\"turn\": 0.5", "\"turn\": 1e999"), NotAPath);
    assert_eq!(with("\"turn\": 0.5", "\"turn\": null"), NotAPath);
    assert_eq!(with("[0, 0, 1]", "[0, 0, 0]"), NotAPath);
    assert_eq!(with("[\"1.2.1.1\"]", "[]"), NotAPath);
    assert_eq!(with("[\"1.2.1.1\"]", "[\"\"]"), NotAPath);
    assert_eq!(with(points, "[[0, 0], [1, 1]]"), NotAPath);
    let bad = |points_: &str| with(points, points_);
    let path = |e: PathError| FileError::Path(e);
    assert_eq!(bad("[]"), path(PathError::TooFewPoints));
    assert_eq!(bad("[[1, 2, 3]]"), path(PathError::TooFewPoints));
    assert_eq!(
        bad("[[1, 2, 3], [1, 2, 3]]"),
        path(PathError::EqualPoints(0))
    );
    assert_eq!(
        bad("[[1, 2, 3], [1e9, 2, 3]]"),
        path(PathError::BadPoint(1))
    );
    assert_eq!(bad("[[0, 0, 0], [9e4, 0, 0]]"), path(PathError::TooLong));
    let many = format!("[{}[0, 0, 0]]", "[1, 2, 3],".repeat(MAX_POINTS));
    assert_eq!(bad(&many), path(PathError::TooManyPoints));
    // Every piece of a good file.
    for end in 0..GOOD.len() - 1 {
        assert_eq!(error(&GOOD[..end]), NotAPath);
    }
    // And with every letter changed: a path that is good, or a refusal.
    for i in 0..GOOD.len() {
        for letter in [b'9', b'-', b'"', b'}', 0xff] {
            let mut bytes = GOOD.as_bytes().to_vec();
            bytes[i] = letter;
            if let Ok((saved, _)) = read_path(&bytes, &here()) {
                assert!(Path::new(&saved.points, saved.across).is_ok());
            }
        }
    }
}

#[test]
fn nothing_is_written_that_could_not_be_read() {
    let mut path = wanted();
    path.points.truncate(1);
    let none = write_path(&path, &here()).unwrap_err();
    assert_eq!(none, FileError::Path(PathError::TooFewPoints));
    let nowhere = write_path(&wanted(), &images("1.2.1", &[], None)).unwrap_err();
    assert_eq!(nowhere, FileError::NoSeries);
}
