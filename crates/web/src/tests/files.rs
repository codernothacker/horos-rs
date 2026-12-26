//! DICOMweb.

use super::*;
use dicom_object::from_reader;

/// The parts of a multipart answer, with their types.
fn parts(reply: &Reply) -> Vec<(String, Vec<u8>)> {
    let kind = reply.header("content-type").unwrap();
    let boundary = kind.split("boundary=").nth(1).unwrap();
    let mark = format!("--{boundary}").into_bytes();
    let find = |from: usize| {
        let mut all = reply.body[from..].windows(mark.len());
        all.position(|w| w == mark).map(|p| p + from)
    };
    let (mut out, mut at) = (Vec::new(), find(0).unwrap());
    while let Some(next) = find(at + 1) {
        let part = &reply.body[at + mark.len() + 2..next - 2];
        let head = part.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let kind = String::from_utf8(part[..head].to_vec()).unwrap();
        out.push((kind, part[head + 4..].to_vec()));
        at = next;
    }
    assert!(
        reply
            .body
            .ends_with(format!("--{boundary}--\r\n").as_bytes())
    );
    out
}

#[test]
fn searching() {
    let house = House::new();
    let count = |target: &str| {
        let reply = house.dicomweb("all", &format!("/dicom-web/{target}"), "");
        assert_eq!(reply.status, 200, "{target} {}", reply.text());
        assert_eq!(reply.header("content-type"), Some("application/dicom+json"));
        reply.json().as_array().unwrap().len()
    };
    assert_eq!(count("studies"), 3);
    assert_eq!(count("studies?PatientID=ID2"), 1);
    assert_eq!(count("studies?PatientID=ID"), 0);
    assert_eq!(count("studies?PatientID=ID*"), 3);
    assert_eq!(count("studies?00100010=test*"), 2);
    assert_eq!(count("studies?PatientName=test%5Epatient%3F"), 2);
    assert_eq!(count("studies?StudyDate=20240112-20240113"), 2);
    assert_eq!(count("studies?StudyDate=20240112"), 1);
    assert_eq!(count("studies?ModalitiesInStudy=MR"), 0);
    assert_eq!(count("studies?ModalitiesInStudy=CT&limit=2"), 2);
    assert_eq!(count("studies?limit=2&offset=2"), 1);
    let two = format!("{},{}", study_uid(1), study_uid(2));
    assert_eq!(count(&format!("studies?StudyInstanceUID={two}")), 2);
    let uid = study_uid(1);
    assert_eq!(count(&format!("studies/{uid}/series?Modality=CT")), 1);
    assert_eq!(count(&format!("studies/{uid}/instances")), 2);
    let series = format!("studies/{uid}/series/{uid}.1/instances");
    assert_eq!(count(&format!("{series}?InstanceNumber=2")), 1);
    assert_eq!(count(&format!("{series}?SOPInstanceUID={uid}.1.1")), 1);

    let more = house.dicomweb("all", "/dicom-web/studies?limit=2", "");
    assert!(more.header("warning").unwrap().starts_with("299"));
    // A condition that is not known would otherwise give too much.
    for bad in [
        "PatientSex=F",
        "StudyDate=x",
        "limit=x",
        "PatientID=1&PatientID=2",
    ] {
        let reply = house.dicomweb("all", &format!("/dicom-web/studies?{bad}"), "");
        assert_eq!(reply.status, 400, "{bad}");
    }
    let one = house.dicomweb("all", "/dicom-web/studies?PatientID=ID2", "");
    let one = one.json()[0].clone();
    assert_eq!(one["00100010"]["Value"][0]["Alphabetic"], "Test^Patient2");
    assert_eq!(one["0020000D"]["Value"][0], study_uid(2));
    assert_eq!(one["00201208"]["Value"][0], 2);
}

#[test]
fn retrieving_files() {
    let house = House::new();
    let uid = study_uid(3);
    let target = format!("/dicom-web/studies/{uid}");
    let usual = "Accept: multipart/related; type=\"application/dicom\"\r\n";
    let reply = house.dicomweb("all", &target, usual);
    let all = parts(&reply);
    assert_eq!(all.len(), 2);
    // Stored in Implicit VR, given in Explicit VR.
    for (kind, bytes) in &all {
        assert!(
            kind.contains("transfer-syntax=1.2.840.10008.1.2.1"),
            "{kind}"
        );
        let object = from_reader(&bytes[128..]).unwrap();
        assert_eq!(object.meta().transfer_syntax(), "1.2.840.10008.1.2.1");
        let element = |tag| {
            object
                .element(tag)
                .unwrap()
                .to_bytes()
                .unwrap()
                .into_owned()
        };
        let number = object.element(tags::INSTANCE_NUMBER).unwrap();
        let original = slice(3, 1, number.to_int().unwrap());
        for tag in [tags::PIXEL_DATA, tags::ROWS] {
            let wanted = original.element(tag).unwrap().to_bytes().unwrap();
            assert_eq!(element(tag), wanted.into_owned());
        }
        // In a file it has an even length, with a blank at its end.
        let name = original.element(tags::PATIENT_NAME).unwrap();
        let name = name.to_bytes().unwrap();
        assert_eq!(element(tags::PATIENT_NAME).trim_ascii_end(), &name[..]);
    }
    let as_stored = "Accept: multipart/related; type=\"application/dicom\"; transfer-syntax=*\r\n";
    let one = format!("{target}/series/{uid}.1/instances/{uid}.1.2");
    let reply = house.dicomweb("all", &one, as_stored);
    let all = parts(&reply);
    assert_eq!(all.len(), 1);
    let files = house.library.study_files(house.id(3)).unwrap();
    let file = files
        .iter()
        .find(|f| f.sop_instance_uid == Some(format!("{uid}.1.2")));
    assert_eq!(all[0].1, std::fs::read(&file.unwrap().path).unwrap());

    let jpeg = "Accept: multipart/related; type=\"application/dicom\"; \
                transfer-syntax=1.2.840.10008.1.2.4.70\r\n";
    assert_eq!(house.dicomweb("all", &one, jpeg).status, 406);
    let other = format!("{target}/series/{uid}.2");
    assert_eq!(house.dicomweb("all", &other, "").status, 404);
}

#[test]
fn headers_frames_and_pictures() {
    let house = House::new();
    let uid = study_uid(1);
    let one = format!("/dicom-web/studies/{uid}/series/{uid}.1/instances/{uid}.1.2");
    let reply = house.dicomweb("all", &format!("{one}/metadata"), "");
    let header = &reply.json()[0];
    assert_eq!(header["00280010"]["Value"][0], 8);
    assert_eq!(header["00100010"]["Value"][0]["Alphabetic"], EVIL);
    assert!(header.get("7FE00010").is_none());
    let study = house.dicomweb("all", &format!("/dicom-web/studies/{uid}/metadata"), "");
    assert_eq!(study.json().as_array().unwrap().len(), 2);

    let frames = house.dicomweb("all", &format!("{one}/frames/1"), "");
    let pixels: Vec<u8> = (0..64u16).flat_map(|v| (v * 7 + 2).to_le_bytes()).collect();
    assert_eq!(parts(&frames)[0].1, pixels);
    assert_eq!(
        house.dicomweb("all", &format!("{one}/frames/2"), "").status,
        404
    );
    assert_eq!(
        house.dicomweb("all", &format!("{one}/frames/0"), "").status,
        400
    );

    let rendered = house.dicomweb("all", &format!("{one}/rendered"), "");
    assert_eq!(rendered.header("content-type"), Some("image/jpeg"));
    let png = "Accept: image/png\r\n";
    let small = format!("{one}/rendered?viewport=4,4&window=-1024,100,linear");
    let small = house.dicomweb("all", &small, png);
    let decoder = png::Decoder::new(std::io::Cursor::new(small.body));
    let reader = decoder.read_info().unwrap();
    assert_eq!((reader.info().width, reader.info().height), (4, 4));
    let huge = format!("{one}/rendered?viewport=999999,999999");
    assert_eq!(house.dicomweb("all", &huge, "").status, 400);

    let wado =
        format!("/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.2");
    let picture = house.dicomweb("all", &wado, "");
    assert_eq!(
        (picture.status, &picture.body[..2]),
        (200, &b"\xFF\xD8"[..])
    );
    let file = format!("{wado}&contentType=application%2Fdicom");
    let file = house.dicomweb("all", &file, "");
    assert_eq!(&file.body[128..132], b"DICM");
    let bad = format!("{wado}&contentType=text%2Fhtml");
    assert_eq!(house.dicomweb("all", &bad, "").status, 406);
}

#[test]
fn several_frames_of_one_image() {
    let house = House::new();
    let mut object = slice(4, 1, 1);
    let text = |tag, text: &str| DataElement::new(tag, VR::IS, text);
    object.put(text(tags::NUMBER_OF_FRAMES, "3"));
    let pixels: Vec<u16> = (0..192).collect();
    let pixels = PrimitiveValue::U16(pixels.into());
    object.put(DataElement::new(tags::PIXEL_DATA, VR::OW, pixels));
    house.import(&[file(object, uids::IMPLICIT_VR_LITTLE_ENDIAN)]);
    let uid = study_uid(4);
    let one = format!("/dicom-web/studies/{uid}/series/{uid}.1/instances/{uid}.1.1");
    let reply = house.dicomweb("all", &format!("{one}/frames/3,1"), "");
    let frame = |n: u16| -> Vec<u8> { (n * 64..(n + 1) * 64).flat_map(u16::to_le_bytes).collect() };
    let all: Vec<Vec<u8>> = parts(&reply).into_iter().map(|p| p.1).collect();
    assert_eq!(all, [frame(2), frame(0)]);
    let reply = house.dicomweb("all", &format!("{one}/frames/1,4"), "");
    assert_eq!(reply.status, 404);
}

/// The large image of the page and all drawn pictures, but not the files.
#[test]
fn a_shutter_of_the_file_covers_what_is_drawn() {
    let house = House::new();
    let mut object = slice(4, 1, 1);
    let text = |tag, text: &str| DataElement::new(tag, VR::IS, text);
    object.put(DataElement::new(tags::SHUTTER_SHAPE, VR::CS, "RECTANGULAR"));
    // Rows 3 to 6 and columns 2 to 5 of 8, counted from 1.
    object.put(text(tags::SHUTTER_UPPER_HORIZONTAL_EDGE, "3"));
    object.put(text(tags::SHUTTER_LOWER_HORIZONTAL_EDGE, "6"));
    object.put(text(tags::SHUTTER_LEFT_VERTICAL_EDGE, "2"));
    object.put(text(tags::SHUTTER_RIGHT_VERTICAL_EDGE, "5"));
    let shade = PrimitiveValue::from(0x4D4D_u16);
    object.put(DataElement::new(
        tags::SHUTTER_PRESENTATION_VALUE,
        VR::US,
        shade,
    ));
    let is_free = |i: usize| (2..6).contains(&(i / 8)) && (1..5).contains(&(i % 8));
    let stored: Vec<u16> = (0..64)
        .map(|i| if is_free(i) { 1500 } else { 3000 })
        .collect();
    let pixels = PrimitiveValue::U16(stored.clone().into());
    object.put(DataElement::new(tags::PIXEL_DATA, VR::OW, pixels));
    let whole = file(object, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let study = house.import(std::slice::from_ref(&whole));

    let all = house.log_in("all");
    let series = house.series(4);
    let target = format!("/api/studies/{}/series/{series}/frames/0", study.0);
    let reply = all.get(&target);
    let (pixels, covered) = reply.body[52..].split_at(128);
    assert_eq!(reply.body[15] & 12, 4);
    for (i, value) in pixels.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(covered[i / 8] >> (i % 8) & 1 == 0, is_free(i), "{i}");
        // Those that are covered do not even go to the browser.
        assert!(is_free(i) || u16::from_le_bytes(*value) == 0, "{i}");
    }
    assert_eq!(covered[8..], [0x4D]);
    assert!(include_str!("../pages/app.js").contains(viewer_engine::COVERED_BY_FILE));

    let uid = study_uid(4);
    let one = format!("/dicom-web/studies/{uid}/series/{uid}.1/instances/{uid}.1.1");
    let wado =
        format!("/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.1");
    let png = "Accept: image/png\r\n";
    for target in [
        format!("{one}/rendered"),
        format!("{one}/rendered?window=0,5000,linear"),
        format!("{one}/frames/1/rendered"),
        format!("{wado}&contentType=image%2Fpng"),
    ] {
        let reply = house.dicomweb("all", &target, png);
        let decoder = png::Decoder::new(std::io::Cursor::new(reply.body));
        let mut reader = decoder.read_info().unwrap();
        let mut dots = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut dots).unwrap();
        for (i, dot) in dots.as_chunks::<3>().0.iter().enumerate() {
            assert_eq!(*dot == [0x4D; 3], !is_free(i), "{target} {i} {dot:?}");
        }
    }

    // The file and its pixels stay as they are.
    let frames = house.dicomweb("all", &format!("{one}/frames/1"), "");
    let stored: Vec<u8> = stored.iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(parts(&frames)[0].1, stored);
    let taken = house.dicomweb(
        "all",
        &format!("{wado}&contentType=application%2Fdicom"),
        "",
    );
    assert_eq!(taken.body, whole);
}

/// Implicit VR: sequences without an end in each other, 200 000 of them.
fn nested() -> Vec<u8> {
    let one = [
        0xFA, 0xFF, 0xFA, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, // a sequence
        0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF, // its item
    ];
    one.repeat(200_000)
}

/// The parser would call itself for each of them, or believe the length.
#[test]
fn what_follows_the_pixels_is_checked_too() {
    let house = House::new();
    let syntax = uids::IMPLICIT_VR_LITTLE_ENDIAN;
    let mut deep = file(slice(4, 1, 1), syntax);
    deep.extend(nested());
    let mut long = file(slice(5, 1, 1), syntax);
    long.extend([0xE1, 0x7F, 0x10, 0x10, 0xF0, 0xFF, 0xFF, 0xFF, 1, 2]);
    // No pixels, then zeros, which end a data set for some readers.
    let mut hidden = slice(6, 1, 1);
    for tag in [tags::PIXEL_DATA, tags::ROWS, tags::COLUMNS] {
        hidden.remove_element(tag);
    }
    let class = uids::BASIC_TEXT_SR_STORAGE;
    hidden.put(DataElement::new(tags::SOP_CLASS_UID, VR::UI, class));
    let mut hidden = file(hidden, syntax);
    hidden.extend([0; 8]);
    hidden.extend(nested());
    for (study, bytes) in [(4, deep), (5, long), (6, hidden)] {
        house.import(std::slice::from_ref(&bytes));
        let uid = study_uid(study);
        let target = format!("/dicom-web/studies/{uid}");
        let reply = house.dicomweb("all", &target, "");
        let all = parts(&reply);
        // As it is, and it says so.
        assert!(
            all[0].0.contains(&format!("transfer-syntax={syntax}\r")) || all[0].0.ends_with(syntax)
        );
        assert_eq!(all[0].1, bytes);
        let reply = house.dicomweb("all", &format!("{target}/metadata"), "");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.json()[0]["0020000D"]["Value"][0], uid);
        let wado = format!(
            "/wado?requestType=WADO&studyUID={uid}&seriesUID={uid}.1&objectUID={uid}.1.1\
             &contentType=application%2Fdicom"
        );
        assert_eq!(house.dicomweb("all", &wado, "").body, bytes);
    }
}

#[test]
fn a_deflated_file_comes_out_uncompressed() {
    let house = House::new();
    let syntax = uids::DEFLATED_EXPLICIT_VR_LITTLE_ENDIAN;
    let plain = file(slice(4, 1, 1), uids::EXPLICIT_VR_LITTLE_ENDIAN);
    // The header of the file is not deflated.
    let start = plain
        .windows(6)
        .position(|w| w == [8, 0, 0x16, 0, b'U', b'I']);
    let mut head = Vec::new();
    let meta = FileMetaTableBuilder::new()
        .transfer_syntax(syntax)
        .media_storage_sop_class_uid(uids::CT_IMAGE_STORAGE)
        .media_storage_sop_instance_uid(format!("{}.1.1", study_uid(4)));
    head.extend([0; 128]);
    head.extend(b"DICM");
    meta.build().unwrap().write(&mut head).unwrap();
    let mut packer = flate2::write::DeflateEncoder::new(head, flate2::Compression::default());
    packer.write_all(&plain[start.unwrap()..]).unwrap();
    house.import(&[packer.finish().unwrap()]);
    let reply = house.dicomweb("all", &format!("/dicom-web/studies/{}", study_uid(4)), "");
    let (kind, bytes) = parts(&reply).remove(0);
    assert!(kind.contains("1.2.840.10008.1.2.1") && !kind.contains(syntax));
    let object = from_reader(&bytes[128..]).unwrap();
    let wanted = slice(4, 1, 1);
    let pixels = |o: &InMemDicomObject| {
        let pixels = o.element(tags::PIXEL_DATA).unwrap();
        pixels.to_bytes().unwrap().into_owned()
    };
    assert_eq!(pixels(&object), pixels(&wanted));
}
