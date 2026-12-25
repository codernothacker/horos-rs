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
