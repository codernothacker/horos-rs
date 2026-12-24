//! Brush ROIs as binary Segmentation objects: one segment and one frame for each.

use std::collections::HashMap;

use dicom_core::{PrimitiveValue, VR};
use dicom_dictionary_std::tags;
use viewer_roi::{Mask, Shape};
use viewer_types::PlaneGeometry;

use crate::codes;
use crate::color::to_cielab;
use crate::data::{Obj, SEGMENTATION, decimal, new_uid, put, put_code, put_items, short};
use crate::geometry::mask_digest;
use crate::save::{Context, Item, NewFile, SaveError, by_series, image_reference};
use crate::{SourceImage, codes::Code};

const SERIES_NUMBER: &str = "5103";
/// Pixel data must stay below 4 GiB, and segment numbers fit 16 bits.
const MAX_PIXEL_BYTES: u64 = 1 << 31;
const MAX_SEGMENTS: usize = 65535;

/// Where a brush ROI went.
pub(crate) struct Place {
    pub file: usize,
    pub segment: u16,
    /// The file has more than one frame, so a reference must name it.
    pub many: bool,
    pub digest: String,
}

pub(crate) struct Segments {
    pub files: Vec<NewFile>,
    /// By tracking UID.
    pub places: HashMap<String, Place>,
}

pub(crate) fn is_outside(mask: &Mask, image: &SourceImage) -> bool {
    let (columns, rows) = (i64::from(image.columns), i64::from(image.rows));
    painted(mask).any(|(c, r)| !(0..columns).contains(&c) || !(0..rows).contains(&r))
}

/// Column and row of each pixel of a mask.
fn painted(mask: &Mask) -> impl Iterator<Item = (i64, i64)> + '_ {
    let (x, y, width, _) = mask.bounds();
    let width = width as usize;
    let set = mask.data().iter().enumerate().filter(|(_, v)| **v != 0);
    set.map(move |(i, _)| {
        let (c, r) = ((i % width) as i64, (i / width) as i64);
        (c + i64::from(x), r + i64::from(y))
    })
}

/// 0 or 1 for each pixel of the image.
fn frame_of(mask: &Mask, columns: u32, rows: u32) -> Vec<u8> {
    let mut frame = vec![0; columns as usize * rows as usize];
    for (c, r) in painted(mask) {
        if (0..i64::from(columns)).contains(&c) && (0..i64::from(rows)).contains(&r) {
            frame[r as usize * columns as usize + c as usize] = 1;
        }
    }
    frame
}

/// The position in the patient, if a segmentation can state it.
fn plane(image: &SourceImage) -> Option<(&PlaneGeometry, &str)> {
    let frame = image.frame_of_reference_uid.as_deref()?;
    Some((image.geometry.as_ref()?, frame))
}

/// Images whose masks fit into one file: same size, scale and orientation.
fn same_file(a: &SourceImage, b: &SourceImage) -> bool {
    let shared = |i: &SourceImage| {
        plane(i).map(|(g, frame)| {
            let measures = [g.row_spacing, g.col_spacing];
            (g.row_dir, g.col_dir, measures, frame.to_owned())
        })
    };
    (a.columns, a.rows) == (b.columns, b.rows)
        && a.slice_thickness == b.slice_thickness
        && shared(a) == shared(b)
}

pub(crate) fn write(
    context: &Context,
    items: &[Item],
    series: &str,
) -> Result<Segments, SaveError> {
    let mut groups: Vec<Vec<(&Item, &Mask)>> = Vec::new();
    for item in items {
        let Shape::Brush(mask) = &item.image.rois[item.index].roi.shape else {
            continue;
        };
        let image = &item.image.image;
        let bits = u64::from(image.columns) * u64::from(image.rows);
        if bits > MAX_PIXEL_BYTES * 8 {
            return Err(SaveError::TooLarge);
        }
        let room = |g: &&mut Vec<(&Item, &Mask)>| {
            same_file(&g[0].0.image.image, image)
                && g.len() < MAX_SEGMENTS
                && bits * (g.len() as u64 + 1) <= MAX_PIXEL_BYTES * 8
        };
        match groups.iter_mut().find(room) {
            Some(group) => group.push((item, mask)),
            None => groups.push(vec![(item, mask)]),
        }
    }
    let mut out = Segments {
        files: Vec::new(),
        places: HashMap::new(),
    };
    for (file, group) in groups.iter().enumerate() {
        let number = context.number * 1000 + file as u32;
        let written = write_file(context, group, series, number, file, &mut out.places)?;
        out.files.push(written);
    }
    Ok(out)
}

fn write_file(
    context: &Context,
    group: &[(&Item, &Mask)],
    series: &str,
    number: u32,
    file: usize,
    places: &mut HashMap<String, Place>,
) -> Result<NewFile, SaveError> {
    let first = &group[0].0.image.image;
    let (columns, rows) = (first.columns, first.rows);
    let frame_bits = columns as usize * rows as usize;
    let bytes = (frame_bits * group.len()).div_ceil(8);
    // Frames follow each other without a gap, the first pixel in the lowest bit.
    let mut pixels = vec![0u8; bytes.next_multiple_of(2)];
    let (mut segments, mut frames) = (Vec::new(), Vec::new());
    for (i, (item, mask)) in group.iter().enumerate() {
        let frame = frame_of(mask, columns, rows);
        for (j, _) in frame.iter().enumerate().filter(|(_, v)| **v != 0) {
            let bit = i * frame_bits + j;
            pixels[bit / 8] |= 1 << (bit % 8);
        }
        // At most MAX_SEGMENTS.
        let segment = (i + 1) as u16;
        let place = Place {
            file,
            segment,
            many: group.len() > 1,
            digest: mask_digest(&frame, columns, rows),
        };
        places.insert(item.uid.clone(), place);
        segments.push(describe(item, segment));
        frames.push(frame_groups(item, segment));
    }

    let mut obj = Obj::new_empty();
    let o = &mut obj;
    context.date_and_time(o);
    put(o, tags::SERIES_NUMBER, VR::IS, SERIES_NUMBER);
    put(o, tags::SERIES_DESCRIPTION, VR::LO, "ROI segmentation");
    put(o, tags::INSTANCE_NUMBER, VR::IS, number.to_string());
    let kind = ["DERIVED", "PRIMARY"].map(String::from);
    let kind = PrimitiveValue::Strs(kind.into_iter().collect());
    put(o, tags::IMAGE_TYPE, VR::CS, kind);
    put(o, tags::CONTENT_LABEL, VR::CS, "ROI");
    put(o, tags::CONTENT_DESCRIPTION, VR::LO, "Brush ROIs");
    crate::data::put_empty(o, tags::CONTENT_CREATOR_NAME, VR::PN);
    let size = |v: u32| {
        u16::try_from(v)
            .map(PrimitiveValue::from)
            .map_err(|_| SaveError::TooLarge)
    };
    put(o, tags::SAMPLES_PER_PIXEL, VR::US, 1u16);
    put(o, tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2");
    let frame_count = group.len().to_string();
    put(o, tags::NUMBER_OF_FRAMES, VR::IS, frame_count);
    put(o, tags::ROWS, VR::US, size(rows)?);
    put(o, tags::COLUMNS, VR::US, size(columns)?);
    put(o, tags::BITS_ALLOCATED, VR::US, 1u16);
    put(o, tags::BITS_STORED, VR::US, 1u16);
    put(o, tags::HIGH_BIT, VR::US, 0u16);
    put(o, tags::PIXEL_REPRESENTATION, VR::US, 0u16);
    let lossy = group.iter().find_map(|(i, _)| i.image.image.lossy.as_ref());
    let flag = if lossy.is_some() { "01" } else { "00" };
    put(o, tags::LOSSY_IMAGE_COMPRESSION, VR::CS, flag);
    if let Some([ratio, method]) = lossy {
        let tag = tags::LOSSY_IMAGE_COMPRESSION_RATIO;
        put(o, tag, VR::DS, ratio.as_str());
        let tag = tags::LOSSY_IMAGE_COMPRESSION_METHOD;
        put(o, tag, VR::CS, method.as_str());
    }
    put(o, tags::SEGMENTATION_TYPE, VR::CS, "BINARY");
    put(o, tags::SEGMENTS_OVERLAP, VR::CS, "UNDEFINED");
    put_items(o, tags::SEGMENT_SEQUENCE, segments);

    let organization = new_uid().ok_or(SaveError::NoRandomNumbers)?;
    let mut dimension = Obj::new_empty();
    let uid = tags::DIMENSION_ORGANIZATION_UID;
    put(&mut dimension, uid, VR::UI, organization.as_str());
    put_items(
        o,
        tags::DIMENSION_ORGANIZATION_SEQUENCE,
        vec![dimension.clone()],
    );
    let pointer = tags::REFERENCED_SEGMENT_NUMBER;
    put(
        &mut dimension,
        tags::DIMENSION_INDEX_POINTER,
        VR::AT,
        pointer,
    );
    let pointer = tags::SEGMENT_IDENTIFICATION_SEQUENCE;
    put(
        &mut dimension,
        tags::FUNCTIONAL_GROUP_POINTER,
        VR::AT,
        pointer,
    );
    let tag = tags::DIMENSION_DESCRIPTION_LABEL;
    put(&mut dimension, tag, VR::LO, "Segment Number");
    put_items(o, tags::DIMENSION_INDEX_SEQUENCE, vec![dimension]);

    let mut shared = Obj::new_empty();
    if let Some((geometry, frame_of_reference)) = plane(first) {
        put(o, tags::FRAME_OF_REFERENCE_UID, VR::UI, frame_of_reference);
        crate::data::put_empty(o, tags::POSITION_REFERENCE_INDICATOR, VR::LO);
        let mut measures = Obj::new_empty();
        let spacing = [geometry.row_spacing, geometry.col_spacing];
        put(
            &mut measures,
            tags::PIXEL_SPACING,
            VR::DS,
            decimals(&spacing),
        );
        if let Some(thickness) = first.slice_thickness {
            let thickness = decimal(thickness);
            put(&mut measures, tags::SLICE_THICKNESS, VR::DS, thickness);
        }
        put_items(&mut shared, tags::PIXEL_MEASURES_SEQUENCE, vec![measures]);
        let mut orientation = Obj::new_empty();
        let axes = [geometry.row_dir, geometry.col_dir].concat();
        let tag = tags::IMAGE_ORIENTATION_PATIENT;
        put(&mut orientation, tag, VR::DS, decimals(&axes));
        let tag = tags::PLANE_ORIENTATION_SEQUENCE;
        put_items(&mut shared, tag, vec![orientation]);
    }
    put_items(o, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![shared]);
    put_items(o, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames);
    let images = group.iter().map(|(item, _)| {
        let i = &item.image.image;
        let (class, instance) = (&i.image.sop_class_uid, &i.image.sop_instance_uid);
        (
            i.series_instance_uid.as_str(),
            class.as_str(),
            instance.as_str(),
        )
    });
    let images = by_series(images, tags::REFERENCED_INSTANCE_SEQUENCE);
    put_items(o, tags::REFERENCED_SERIES_SEQUENCE, images);
    let pixels = PrimitiveValue::U8(pixels.into());
    put(o, tags::PIXEL_DATA, VR::OB, pixels);
    context.file(obj, SEGMENTATION, "SEG", series, false)
}

fn decimals(values: &[f64]) -> PrimitiveValue {
    PrimitiveValue::Strs(values.iter().map(|&v| decimal(v)).collect())
}

fn describe(item: &Item, segment: u16) -> Obj {
    // Nobody said what was painted, so the codes say only that it is a region.
    const CATEGORY: Code = codes::SPATIAL_CONCEPT;
    let roi = &item.image.rois[item.index].roi;
    let mut s = Obj::new_empty();
    put(&mut s, tags::SEGMENT_NUMBER, VR::US, segment);
    let label = Some(short(&item.label, 64)).filter(|l| !l.is_empty());
    let label = label.unwrap_or_else(|| format!("ROI {segment}"));
    put(&mut s, tags::SEGMENT_LABEL, VR::LO, label);
    put(&mut s, tags::SEGMENT_ALGORITHM_TYPE, VR::CS, "MANUAL");
    let tag = tags::SEGMENTED_PROPERTY_CATEGORY_CODE_SEQUENCE;
    put_code(&mut s, tag, &CATEGORY);
    let tag = tags::SEGMENTED_PROPERTY_TYPE_CODE_SEQUENCE;
    put_code(&mut s, tag, &codes::IMAGE_REGION);
    let color = PrimitiveValue::U16(to_cielab(roi.color).into_iter().collect());
    put(
        &mut s,
        tags::RECOMMENDED_DISPLAY_CIE_LAB_VALUE,
        VR::US,
        color,
    );
    put(&mut s, tags::TRACKING_ID, VR::UT, item.label.as_str());
    put(&mut s, tags::TRACKING_UID, VR::UI, item.uid.as_str());
    s
}

fn frame_groups(item: &Item, segment: u16) -> Obj {
    let image = &item.image.image;
    let mut frame = Obj::new_empty();
    let mut content = Obj::new_empty();
    let index = u32::from(segment);
    put(&mut content, tags::DIMENSION_INDEX_VALUES, VR::UL, index);
    put_items(&mut frame, tags::FRAME_CONTENT_SEQUENCE, vec![content]);
    if let Some((geometry, _)) = plane(image) {
        let mut position = Obj::new_empty();
        let tag = tags::IMAGE_POSITION_PATIENT;
        put(&mut position, tag, VR::DS, decimals(&geometry.origin));
        put_items(&mut frame, tags::PLANE_POSITION_SEQUENCE, vec![position]);
    }
    let mut source = image_reference(image);
    let tag = tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE;
    put_code(&mut source, tag, &codes::SOURCE_IMAGE);
    put(
        &mut source,
        tags::SPATIAL_LOCATIONS_PRESERVED,
        VR::CS,
        "YES",
    );
    let mut derivation = Obj::new_empty();
    let tag = tags::DERIVATION_CODE_SEQUENCE;
    put_code(&mut derivation, tag, &codes::SEGMENTATION);
    put_items(&mut derivation, tags::SOURCE_IMAGE_SEQUENCE, vec![source]);
    put_items(
        &mut frame,
        tags::DERIVATION_IMAGE_SEQUENCE,
        vec![derivation],
    );
    let mut identification = Obj::new_empty();
    let tag = tags::REFERENCED_SEGMENT_NUMBER;
    put(&mut identification, tag, VR::US, segment);
    let tag = tags::SEGMENT_IDENTIFICATION_SEQUENCE;
    put_items(&mut frame, tag, vec![identification]);
    frame
}
