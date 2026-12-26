//! The measurement report: TID 1500 in a Comprehensive SR document.
//!
//! Outlines, points and brushes are planar ROIs (TID 1410). Lines, angles and arrows
//! have no region; they are measurement groups (TID 1501) with the coordinates below
//! the value that was measured on them.

use dicom_core::VR;
use dicom_dictionary_std::tags;
use viewer_roi::Shape;

use crate::codes::{self, Code};
use crate::data::{Obj, SEGMENTATION, clean, decimal, put, put_code, put_items};
use crate::geometry::Graphic;
use crate::save::{Context, Item, by_series, image_reference, measured, reference};
use crate::seg::Segments;
use crate::{Measurement, Version};

const SERIES_NUMBER: &str = "5102";
/// Of this program, whatever its name will be.
const DEVICE_UID: &str = "2.25.84203661973520418857209931462571830917";

const CONTAINS: &str = "CONTAINS";
const CONTEXT: &str = "HAS OBS CONTEXT";
const MODIFIER: &str = "HAS CONCEPT MOD";

fn content(relation: &str, value_type: &str, name: Option<&Code>) -> Obj {
    let mut item = Obj::new_empty();
    put(&mut item, tags::RELATIONSHIP_TYPE, VR::CS, relation);
    put(&mut item, tags::VALUE_TYPE, VR::CS, value_type);
    if let Some(name) = name {
        put_code(&mut item, tags::CONCEPT_NAME_CODE_SEQUENCE, name);
    }
    item
}

fn text(relation: &str, name: &Code, value: &str) -> Obj {
    let mut item = content(relation, "TEXT", Some(name));
    put(&mut item, tags::TEXT_VALUE, VR::UT, value);
    item
}

fn uid(name: &Code, value: &str) -> Obj {
    let mut item = content(CONTEXT, "UIDREF", Some(name));
    put(&mut item, tags::UID, VR::UI, value);
    item
}

fn coded(relation: &str, name: &Code, value: &Code) -> Obj {
    let mut item = content(relation, "CODE", Some(name));
    put_code(&mut item, tags::CONCEPT_CODE_SEQUENCE, value);
    item
}

fn image(relation: &str, name: Option<&Code>, target: Obj) -> Obj {
    let mut item = content(relation, "IMAGE", name);
    put_items(&mut item, tags::REFERENCED_SOP_SEQUENCE, vec![target]);
    item
}

fn make_container(item: &mut Obj, template: Option<&str>, children: Vec<Obj>) {
    put(item, tags::CONTINUITY_OF_CONTENT, VR::CS, "SEPARATE");
    if let Some(template) = template {
        let mut t = Obj::new_empty();
        put(&mut t, tags::MAPPING_RESOURCE, VR::CS, "DCMR");
        put(&mut t, tags::TEMPLATE_IDENTIFIER, VR::CS, template);
        put_items(item, tags::CONTENT_TEMPLATE_SEQUENCE, vec![t]);
    }
    if !children.is_empty() {
        put_items(item, tags::CONTENT_SEQUENCE, children);
    }
}

fn coordinates(relation: &str, graphic: &Graphic, target: Obj) -> Obj {
    let mut item = content(relation, "SCOORD", Some(&graphic.purpose));
    let points: Vec<f32> = graphic.points.iter().flatten().copied().collect();
    let points = dicom_core::PrimitiveValue::F32(points.into());
    put(&mut item, tags::GRAPHIC_DATA, VR::FL, points);
    put(&mut item, tags::GRAPHIC_TYPE, VR::CS, graphic.kind.term());
    let source = image("SELECTED FROM", None, target);
    put_items(&mut item, tags::CONTENT_SEQUENCE, vec![source]);
    item
}

fn number(m: &Measurement, mut inferred_from: Vec<Obj>) -> Obj {
    let mut item = content(CONTAINS, "NUM", Some(&m.quantity));
    if let Some(value) = m.value {
        let mut v = Obj::new_empty();
        put(&mut v, tags::NUMERIC_VALUE, VR::DS, decimal(value));
        // A decimal string holds only 16 characters.
        put(&mut v, tags::FLOATING_POINT_VALUE, VR::FD, value);
        let unit = tags::MEASUREMENT_UNITS_CODE_SEQUENCE;
        put_code(&mut v, unit, &m.unit);
        put_items(&mut item, tags::MEASURED_VALUE_SEQUENCE, vec![v]);
    } else {
        put_items(&mut item, tags::MEASURED_VALUE_SEQUENCE, Vec::new());
        let qualifier = tags::NUMERIC_VALUE_QUALIFIER_CODE_SEQUENCE;
        put_code(&mut item, qualifier, &codes::NOT_A_NUMBER);
    }
    let mut children = Vec::new();
    if let Some(method) = &m.method {
        children.push(coded(MODIFIER, &codes::METHOD, method));
    }
    if let Some(derivation) = &m.derivation {
        children.push(coded(MODIFIER, &codes::DERIVATION, derivation));
    }
    children.append(&mut inferred_from);
    if !children.is_empty() {
        put_items(&mut item, tags::CONTENT_SEQUENCE, children);
    }
    item
}

fn group(item: &Item, segments: &Segments) -> Obj {
    let roi = &item.image.rois[item.index].roi;
    let source = || image_reference(&item.image.image);
    let mut children = vec![
        text(CONTEXT, &codes::TRACKING_ID, &item.label),
        uid(&codes::TRACKING_UID, &item.uid),
    ];
    let planar = match roi.shape {
        Shape::Length { .. }
        | Shape::Angle { .. }
        | Shape::Cobb { .. }
        | Shape::Axis(_)
        | Shape::Perpendicular { .. }
        | Shape::OpenPolygon(_)
        | Shape::Arrow { .. } => false,
        Shape::Rect { .. }
        | Shape::Oval { .. }
        | Shape::ClosedPolygon(_)
        | Shape::Pencil(_)
        | Shape::Point(_)
        | Shape::Text { .. }
        | Shape::Layer(_)
        | Shape::Brush(_) => true,
    };
    let measured = measured(item);
    // An arrow has coordinates but no value.
    let below_value = !planar && !matches!(roi.shape, Shape::Arrow { .. });
    if let Some(place) = segments.places.get(&item.uid) {
        let mut target = reference(SEGMENTATION, &segments.files[place.file].sop_instance_uid);
        if place.many {
            let frame = place.segment.to_string();
            put(&mut target, tags::REFERENCED_FRAME_NUMBER, VR::IS, frame);
        }
        let tag = tags::REFERENCED_SEGMENT_NUMBER;
        put(&mut target, tag, VR::US, place.segment);
        children.push(image(CONTAINS, Some(&codes::REFERENCED_SEG_FRAME), target));
        let name = &codes::SOURCE_FOR_SEGMENTATION;
        children.push(image(CONTAINS, Some(name), source()));
    } else if !below_value {
        let regions = item.graphics.iter();
        children.extend(regions.map(|g| coordinates(CONTAINS, g, source())));
    }
    for (i, m) in measured.iter().enumerate() {
        // Each line of an axis or of perpendiculars has a value of its own.
        let own = matches!(roi.shape, Shape::Axis(_) | Shape::Perpendicular { .. });
        let from = item.graphics.iter().enumerate();
        let from = from.filter(|(n, _)| below_value && i == if own { *n } else { 0 });
        let from = from
            .map(|(_, g)| g)
            .map(|g| coordinates("INFERRED FROM", g, source()));
        children.push(number(m, from.collect()));
    }
    if let Shape::Text { text: t, .. } = &roi.shape {
        let t = clean(t);
        if !t.is_empty() {
            children.push(text(CONTAINS, &codes::FINDING, &t));
        }
    }
    let comments = clean(&roi.comments);
    if !comments.is_empty() {
        children.push(text(CONTAINS, &codes::COMMENT, &comments));
    }
    let mut out = content(CONTAINS, "CONTAINER", Some(&codes::GROUP));
    let template = if planar { "1410" } else { "1501" };
    make_container(&mut out, Some(template), children);
    out
}

pub(crate) fn write(
    context: &Context,
    items: &[Item],
    segments: &Segments,
    before: &[Version],
) -> Obj {
    let study = context.set.header.study_instance_uid();
    let mut obj = Obj::new_empty();
    let o = &mut obj;
    put(o, tags::SERIES_NUMBER, VR::IS, SERIES_NUMBER);
    put(o, tags::SERIES_DESCRIPTION, VR::LO, "ROI measurements");
    let tag = tags::REFERENCED_PERFORMED_PROCEDURE_STEP_SEQUENCE;
    put_items(o, tag, Vec::new());
    put(o, tags::INSTANCE_NUMBER, VR::IS, context.number.to_string());
    context.date_and_time(o);
    put(o, tags::COMPLETION_FLAG, VR::CS, "PARTIAL");
    put(o, tags::VERIFICATION_FLAG, VR::CS, "UNVERIFIED");
    put_items(o, tags::PERFORMED_PROCEDURE_CODE_SEQUENCE, Vec::new());

    let of_study = |series: Vec<Obj>| {
        let mut item = Obj::new_empty();
        put(&mut item, tags::STUDY_INSTANCE_UID, VR::UI, study);
        put_items(&mut item, tags::REFERENCED_SERIES_SEQUENCE, series);
        vec![item]
    };
    let images = items.iter().map(|item| {
        let i = &item.image.image;
        let (class, instance) = (&i.image.sop_class_uid, &i.image.sop_instance_uid);
        (
            i.series_instance_uid.as_str(),
            class.as_str(),
            instance.as_str(),
        )
    });
    let masks = segments.files.iter().map(|f| {
        let (class, instance) = (&f.sop_class_uid, &f.sop_instance_uid);
        (
            f.series_instance_uid.as_str(),
            class.as_str(),
            instance.as_str(),
        )
    });
    let evidence = by_series(images.chain(masks), tags::REFERENCED_SOP_SEQUENCE);
    if !evidence.is_empty() {
        let tag = tags::CURRENT_REQUESTED_PROCEDURE_EVIDENCE_SEQUENCE;
        put_items(o, tag, of_study(evidence));
    }
    let before = before.iter().map(|v| {
        let (class, instance) = (&v.sop_class_uid, &v.sop_instance_uid);
        (
            v.series_instance_uid.as_str(),
            class.as_str(),
            instance.as_str(),
        )
    });
    let before = by_series(before, tags::REFERENCED_SOP_SEQUENCE);
    if !before.is_empty() {
        put_items(o, tags::PREDECESSOR_DOCUMENTS_SEQUENCE, of_study(before));
    }

    let mut measurements = content(CONTAINS, "CONTAINER", Some(&codes::IMAGING_MEASUREMENTS));
    let groups = items.iter().map(|item| group(item, segments)).collect();
    make_container(&mut measurements, None, groups);
    let mut children = vec![coded(MODIFIER, &codes::LANGUAGE, &codes::ENGLISH)];
    if let Some(software) = context.software {
        let known = |s: &str| {
            let s = clean(s);
            if s.is_empty() { "Unknown".into() } else { s }
        };
        let model = format!("{} {}", known(&software.name), known(&software.version));
        let maker = known(&software.manufacturer);
        children.extend([
            coded(CONTEXT, &codes::OBSERVER_TYPE, &codes::DEVICE),
            uid(&codes::DEVICE_UID, DEVICE_UID),
            text(CONTEXT, &codes::DEVICE_NAME, &known(&software.name)),
            text(CONTEXT, &codes::DEVICE_MANUFACTURER, &maker),
            text(CONTEXT, &codes::DEVICE_MODEL, &model),
        ]);
    }
    let reported = &codes::PROCEDURE_REPORTED;
    children.push(coded(MODIFIER, reported, &codes::IMAGING_PROCEDURE));
    children.push(measurements);
    put(o, tags::VALUE_TYPE, VR::CS, "CONTAINER");
    put_code(o, tags::CONCEPT_NAME_CODE_SEQUENCE, &codes::REPORT);
    make_container(o, Some("1500"), children);
    obj
}
