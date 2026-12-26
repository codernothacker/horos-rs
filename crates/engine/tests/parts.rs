//! Series divided into stacks and places.

use std::sync::Arc;

use viewer_engine::{FileHeader, FrameHeader, PartsBy, PartsError, parts};
use viewer_types::PlaneGeometry;

/// Number, height, and whether it is coronal.
fn header(number: i32, height: f64, coronal: bool) -> Arc<FrameHeader> {
    let col_dir = if coronal {
        [0.0, 0.0, -1.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let geometry = PlaneGeometry {
        origin: if coronal {
            [0.0, height, 0.0]
        } else {
            [0.0, 0.0, height]
        },
        row_dir: [1.0, 0.0, 0.0],
        col_dir,
        col_spacing: 1.0,
        row_spacing: 1.0,
    };
    Arc::new(FrameHeader {
        file: Arc::new(FileHeader {
            instance_number: Some(number),
            frame_of_reference_uid: Some("1.2".into()),
            ..FileHeader::default()
        }),
        width: 64,
        height: 64,
        geometry: Some(geometry),
        ..FrameHeader::default()
    })
}

fn images(all: &[Arc<FrameHeader>], by: PartsBy) -> Vec<Vec<usize>> {
    let parts = parts(all, by).unwrap();
    parts.into_iter().map(|p| p.images).collect()
}

#[test]
fn a_stack_ends_where_the_images_turn_back_jump_or_lie_in_another_direction() {
    let heights = [0.0, 5.0, 10.0, 0.0, 5.0, 10.0, 60.0, 65.0];
    let mut all: Vec<_> = (1..)
        .zip(heights)
        .map(|(i, h)| header(i, h, false))
        .collect();
    all.extend([header(9, 0.0, true), header(10, 5.0, true)]);
    let wanted = [vec![0, 1, 2], vec![3, 4, 5], vec![6, 7], vec![8, 9]];
    assert_eq!(images(&all, PartsBy::Stack), wanted);
    // As they were taken, in whatever order they come.
    all.reverse();
    let wanted = [vec![9, 8, 7], vec![6, 5, 4], vec![3, 2], vec![1, 0]];
    assert_eq!(images(&all, PartsBy::Stack), wanted);
    assert_eq!(parts(&all[7..], PartsBy::Stack), Err(PartsError::OneStack));
    let twice = [header(1, 0.0, false), header(2, 0.0, false)];
    assert_eq!(parts(&twice, PartsBy::Stack), Err(PartsError::Repeats));
}

#[test]
fn a_place_has_all_of_its_images_as_they_were_taken() {
    let heights = [5.0, 0.0, 10.0, 5.0, 0.0];
    let mut all: Vec<_> = (1..)
        .zip(heights)
        .map(|(i, h)| header(i, h, false))
        .collect();
    all.push(header(6, 5.0, true));
    let found = parts(&all, PartsBy::Place).unwrap();
    let places: Vec<_> = found.iter().map(|p| p.images.clone()).collect();
    assert_eq!(places, [vec![1, 4], vec![0, 3], vec![2], vec![5]]);
    assert_eq!(found[1].name, "Place 2 of 4");
    let once = &all[..3];
    assert_eq!(parts(once, PartsBy::Place), Err(PartsError::OnePlaceEach));
}

#[test]
fn without_a_position_there_are_no_parts() {
    let mut bare = (*header(2, 0.0, false)).clone();
    bare.geometry = None;
    let all = [header(1, 0.0, false), Arc::new(bare)];
    for by in [PartsBy::Place, PartsBy::Stack] {
        assert_eq!(parts(&all, by), Err(PartsError::NoPosition { frame: 1 }));
    }
    assert!(matches!(
        parts(&all, PartsBy::Time),
        Err(PartsError::Time(_))
    ));
}
