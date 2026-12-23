mod common;

use std::fs;

use common::*;
use viewer_surface::*;

fn mesh() -> Mesh {
    let v = awkward(1.5, 28.0, arms);
    extract(&v, &Options::new(0.0, Side::Above), &Control::default()).unwrap()
}

fn written(m: &Mesh, format: Format, axes: Axes) -> Vec<u8> {
    let mut out = Vec::new();
    m.write_to(&mut out, format, axes, &Control::default())
        .unwrap();
    out
}

fn numbers(line: &str) -> Vec<f32> {
    line.split_whitespace()
        .filter_map(|w| w.parse().ok())
        .collect()
}

/// Positions of the three corners of every triangle.
type Soup = Vec<[[f32; 3]; 3]>;

fn soup(m: &Mesh, sign: f32) -> Soup {
    let turn = |[x, y, z]: [f32; 3]| [sign * x, sign * y, z];
    m.triangles
        .iter()
        .map(|t| t.map(|v| turn(m.vertices[v as usize])))
        .collect()
}

#[test]
fn every_format_holds_the_same_positions() {
    let m = mesh();
    for (axes, sign, name) in [(Axes::Lps, 1.0, "LPS"), (Axes::Ras, -1.0, "RAS")] {
        let expected = soup(&m, sign);

        let stl = written(&m, Format::StlBinary, axes);
        assert_eq!(stl.len(), 84 + 50 * m.triangles.len());
        let header = String::from_utf8(stl[..80].to_vec()).unwrap();
        assert!(!header.starts_with("solid") && header.contains("mm") && header.contains(name));
        assert!(header.contains("head)"), "cut off: {header}");
        let got: Soup = stl[84..]
            .chunks(50)
            .map(|r| {
                let f = |i: usize| f32::from_le_bytes(r[4 * i..4 * i + 4].try_into().unwrap());
                [[f(3), f(4), f(5)], [f(6), f(7), f(8)], [f(9), f(10), f(11)]]
            })
            .collect();
        assert_eq!(got, expected);

        let text = String::from_utf8(written(&m, Format::StlAscii, axes)).unwrap();
        assert!(text.starts_with("solid mesh, unit mm") && text.contains(name));
        let points: Vec<Vec<f32>> = text
            .lines()
            .filter(|l| l.contains("vertex"))
            .map(numbers)
            .collect();
        assert_eq!(points.concat(), expected.as_flattened().as_flattened());

        let text = String::from_utf8(written(&m, Format::Obj, axes)).unwrap();
        assert!(text.starts_with("# unit mm") && text.contains(name));
        let v: Vec<Vec<f32>> = text
            .lines()
            .filter(|l| l.starts_with("v "))
            .map(numbers)
            .collect();
        let f: Vec<f32> = text
            .lines()
            .filter(|l| l.starts_with("f "))
            .flat_map(|l| {
                numbers(l)
                    .into_iter()
                    .flat_map(|i| v[i as usize - 1].clone())
            })
            .collect();
        assert_eq!(f, expected.as_flattened().as_flattened());
    }
}

#[test]
fn files_are_replaced_only_on_success() {
    let folder = std::env::temp_dir().join(format!("viewer-surface-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("out.stl");
    let list = || fs::read_dir(&folder).unwrap().count();
    let control = Control::default();
    let m = mesh();

    fs::write(&path, "old").unwrap();
    let cancel = true.into();
    let stopped = Control {
        cancel: Some(&cancel),
        progress: None,
    };
    let r = m.export(&path, Format::StlBinary, Axes::Lps, &stopped);
    assert!(matches!(r, Err(Error::Cancelled)));
    let r = Mesh::default().export(&path, Format::StlBinary, Axes::Lps, &control);
    assert!(matches!(r, Err(Error::Empty)));
    assert_eq!((fs::read(&path).unwrap(), list()), (b"old".to_vec(), 1));

    m.export(&path, Format::StlBinary, Axes::Lps, &control)
        .unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        written(&m, Format::StlBinary, Axes::Lps)
    );
    assert_eq!(list(), 1);

    // The target is a folder, so the last step fails.
    let blocked = folder.join("folder");
    fs::create_dir_all(blocked.join("full")).unwrap();
    let e = m
        .export(&blocked, Format::Obj, Axes::Lps, &control)
        .unwrap_err();
    assert!(matches!(e, Error::Io(_)) && !e.to_string().contains("viewer-surface-"));
    assert_eq!(list(), 2);
    let missing = folder.join("missing").join("a.stl");
    assert!(
        m.export(&missing, Format::Obj, Axes::Lps, &control)
            .is_err()
    );
    fs::remove_dir_all(&folder).unwrap();
}
