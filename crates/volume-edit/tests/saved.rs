//! Cuts as bytes, also damaged ones.

mod common;

use common::*;
use std::ops::ControlFlow;
use viewer_types::Volume;
use viewer_volume_edit::grow::Criterion;
use viewer_volume_edit::*;

fn noise(dims: [u32; 3], seed: u64) -> Volume {
    let mut random = Random(seed);
    let mut volume = tilted(dims, |_, _, _| 0.0);
    volume.voxels = volume
        .voxels
        .iter()
        .map(|_| random.below(100) as f32)
        .collect();
    volume
}

/// With everything hidden that is connected to a voxel within a range.
fn hidden(volume: &Volume, seed: [u32; 3], low: f64) -> VolumeEdit {
    let mut edit = VolumeEdit::new(volume, 1 << 20).unwrap();
    let mut options = PickOptions::new(Criterion::Range { low, high: 200.0 }, None);
    options.widen = [0; 3];
    let found = edit.pick(volume, seed, &options, &mut go()).unwrap();
    edit.apply(found.change).unwrap();
    edit
}

fn load(volume: &Volume, bytes: &[u8]) -> Result<VolumeEdit, EditError> {
    VolumeEdit::load(volume, 1 << 20, bytes, &mut go())
}

/// The hash at the end, made right again after a change. Written anew from the description of
/// the format.
fn sealed(mut bytes: Vec<u8>) -> Vec<u8> {
    let end = bytes.len() - 8;
    let mut hash = end as u64;
    for start in (0..end).step_by(8) {
        let mut value = 0;
        for (i, b) in bytes[start..end.min(start + 8)].iter().enumerate() {
            value += u64::from(*b) << (8 * i);
        }
        hash = (hash ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        hash ^= hash >> 32;
    }
    bytes[end..].copy_from_slice(&hash.to_le_bytes());
    bytes
}

#[test]
fn saved_and_loaded() {
    // Scattered voxels, about seven of ten, are kept as words, whole rows as runs; the last one hides nothing.
    let scattered = noise([70, 21, 13], 1);
    let block = cubes([70, 21, 13], |_, y, _| if y < 9 { 150.0 } else { 0.0 });
    let seed = |v: &Volume| {
        let i = v.voxels.iter().position(|v| *v >= 30.0).unwrap() as u32;
        [i % 70, i / 70 % 21, i / 1470]
    };
    let cases = [
        (
            hidden(&scattered, seed(&scattered), 30.0),
            &scattered,
            false,
        ),
        (hidden(&block, [0; 3], 55.0), &block, true),
        (VolumeEdit::new(&block, 0).unwrap(), &block, true),
    ];
    for (edit, volume, runs) in cases {
        let bytes = edit.save(volume, &mut go()).unwrap();
        assert_eq!(bytes[40..48] == [0; 8], runs);
        assert!(bytes.len() as u64 <= VolumeEdit::largest_save(volume.dims).unwrap());
        assert_eq!(sealed(bytes.clone()), bytes);
        let mut back = load(volume, &bytes).unwrap();
        assert_eq!(back.bits(), edit.bits());
        assert_eq!(back.hidden_voxels(), edit.hidden_voxels());
        assert_eq!((back.undo_steps(), back.redo_steps()), (0, 0));
        // It goes on from there.
        let all = back.restore_all().unwrap();
        assert_eq!(all.voxels(), edit.hidden_voxels());
        back.apply(all).unwrap();
        assert_eq!(back.hidden_voxels(), 0);
    }
}

#[test]
fn the_bytes_by_hand() {
    // Two rows of 70 voxels, with 58 unused bits after each.
    let volume = cubes([70, 3, 1], |_, y, _| if y < 2 { 150.0 } else { 0.0 });
    let bytes = hidden(&volume, [0; 3], 55.0)
        .save(&volume, &mut go())
        .unwrap();
    assert_eq!(&bytes[..12], b"VOLCUTS\0\x01\0\0\0");
    assert_eq!(bytes[12..24], [70, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(bytes[32..40], [140, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        bytes[40..bytes.len() - 8],
        [0, 0, 0, 0, 0, 0, 0, 0, 0, 70, 58, 70]
    );
}

#[test]
fn cuts_of_another_volume() {
    let volume = noise([70, 21, 13], 1);
    let edit = hidden(&volume, [0; 3], 0.0);
    let bytes = edit.save(&volume, &mut go()).unwrap();
    // One other value in the last place, two slices changed, another shape of the same size.
    let changed = |f: &dyn Fn(&mut Vec<f32>)| {
        let mut values = volume.voxels.to_vec();
        f(&mut values);
        Volume {
            voxels: values.into(),
            ..volume.clone()
        }
    };
    let last = changed(&|v| *v.last_mut().unwrap() += 1.0);
    let swapped = changed(&|v| v.rotate_left(70 * 21));
    let turned = Volume {
        dims: [70, 13, 21],
        ..volume.clone()
    };
    for other in [&last, &swapped, &turned] {
        assert_eq!(load(other, &bytes).unwrap_err(), EditError::OtherVolume);
    }
    // Where it is in the patient does not matter.
    let mut moved = volume.clone();
    moved.first_slice.origin[0] += 1.0;
    assert!(load(&moved, &bytes).is_ok());
    assert_eq!(edit.save(&last, &mut go()).map(|_| ()), Ok(()));
    assert_eq!(
        edit.save(&moved, &mut go()).unwrap_err(),
        EditError::OtherVolume
    );

    let mut stop = |_: Progress| ControlFlow::Break(());
    assert_eq!(
        edit.save(&volume, &mut stop).unwrap_err(),
        EditError::Cancelled
    );
    let error = VolumeEdit::load(&volume, 0, &bytes, &mut stop).unwrap_err();
    assert_eq!(error, EditError::Cancelled);
}

#[test]
fn damaged_bytes() {
    let volume = noise([70, 9, 5], 3);
    let block = cubes([70, 9, 5], |_, y, _| if y < 4 { 150.0 } else { 0.0 });
    let at = volume.voxels.iter().position(|v| *v >= 40.0).unwrap() as u32;
    let words = hidden(&volume, [at % 70, at / 70 % 9, at / 630], 40.0);
    let words = words.save(&volume, &mut go()).unwrap();
    let runs = hidden(&block, [0; 3], 55.0)
        .save(&block, &mut go())
        .unwrap();
    assert!(words[40] != 0 && runs[40] == 0);
    let mut random = Random(9);
    let mut refused = 0;
    for (volume, good) in [(&volume, &words), (&block, &runs)] {
        // Cut off anywhere, and any byte changed.
        for n in 0..good.len() {
            assert_eq!(
                load(volume, &good[..n]).unwrap_err(),
                EditError::Damaged,
                "{n}"
            );
            let mut bytes = good.clone();
            bytes[n] ^= 1 << random.below(8);
            let error = load(volume, &bytes).unwrap_err();
            let newer = matches!(error, EditError::NewerVersion(_)) && (8..12).contains(&n);
            assert!(error == EditError::Damaged || newer, "{n} {error:?}");
        }
        // Changes that the hash at the end does not show: no panic, and what is taken is whole.
        for _ in 0..4000 {
            let mut bytes = good.clone();
            for _ in 0..1 + random.below(4) {
                let i = 24 + random.below(bytes.len() as u32 - 32) as usize;
                bytes[i] = random.below(256) as u8;
            }
            if random.below(3) == 0 {
                bytes.truncate(48 + 8 + random.below(bytes.len() as u32 - 56) as usize);
            }
            match load(volume, &sealed(bytes)) {
                Ok(edit) => {
                    assert_eq!(edit.hidden_voxels(), 70 * 9 * 5 - count(&shown(&edit)));
                }
                Err(EditError::Damaged | EditError::OtherVolume) => refused += 1,
                Err(e) => panic!("{e:?}"),
            }
        }
        // Larger than any set for this volume.
        let mut long = good.clone();
        let largest = VolumeEdit::largest_save(volume.dims).unwrap() as usize;
        assert_eq!(largest, 48 + 2 * 9 * 5 * 8 + 8);
        long.resize(largest + 1, 0);
        assert_eq!(load(volume, &sealed(long)).unwrap_err(), EditError::Damaged);
    }
    assert!(refused > 6000, "{refused}");

    // Bits after the last column: a run of 71.
    let mut bytes = runs.clone();
    assert_eq!(bytes[48..50], [0, 70]);
    (bytes[49], bytes[50], bytes[32]) = (71, 57, bytes[32] + 1);
    assert_eq!(
        load(&block, &sealed(bytes)).unwrap_err(),
        EditError::Damaged
    );
    let mut newer = runs.clone();
    newer[8] = 2;
    assert_eq!(
        load(&block, &sealed(newer)).unwrap_err(),
        EditError::NewerVersion(2)
    );
    assert_eq!(VolumeEdit::largest_save([u32::MAX; 3]), None);
}
