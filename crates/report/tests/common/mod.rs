//! Made-up files.

#![allow(dead_code)]

use viewer_dicom_core::DicomFile;

/// For `crates/report/ci`, which looks at the files with other programs.
pub fn keep(name: &str, bytes: &[u8]) {
    if let Some(folder) = std::env::var_os("VIEWER_REPORT_OUT") {
        std::fs::write(std::path::Path::new(&folder).join(name), bytes).unwrap();
    }
}

/// A grey ramp, as a real PNG file.
pub fn picture() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 256, 128);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    let row = || 0..=255u8;
    let pixels: Vec<u8> = (0..128).flat_map(|_| row()).collect();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

/// Explicit VR Little Endian, with short values only.
pub fn dicom(elements: &[(u16, u16, &str, &[u8])]) -> DicomFile {
    let mut meta = Vec::new();
    let put = |out: &mut Vec<u8>, group: u16, element: u16, vr: &str, value: &[u8]| {
        out.extend(group.to_le_bytes());
        out.extend(element.to_le_bytes());
        out.extend(vr.as_bytes());
        let len = value.len() + value.len() % 2;
        if vr == "SQ" || vr == "UT" {
            out.extend([0, 0]);
            out.extend((len as u32).to_le_bytes());
        } else {
            out.extend((len as u16).to_le_bytes());
        }
        out.extend(value);
        if value.len() % 2 == 1 {
            out.push(if vr == "UI" { 0 } else { b' ' });
        }
    };
    put(&mut meta, 2, 2, "UI", b"1.2.840.10008.5.1.4.1.1.7");
    put(&mut meta, 2, 3, "UI", b"1.2.3");
    put(&mut meta, 2, 0x10, "UI", b"1.2.840.10008.1.2.1");
    let mut out = vec![0; 128];
    out.extend(b"DICM");
    put(&mut out, 2, 0, "UL", &(meta.len() as u32).to_le_bytes());
    out.extend(meta);
    for (group, element, vr, value) in elements {
        put(&mut out, *group, *element, vr, value);
    }
    DicomFile::from_bytes(out).unwrap()
}

pub fn study() -> DicomFile {
    // An item with a code meaning.
    let mut item = vec![0xFE, 0xFF, 0x00, 0xE0, 16, 0, 0, 0];
    item.extend([0x08, 0x00, 0x04, 0x01, b'L', b'O', 8, 0]);
    item.extend(b"Thorax &");
    dicom(&[
        (8, 5, "CS", b"ISO_IR 192"),
        (8, 0x16, "UI", b"1.2.840.10008.5.1.4.1.1.7"),
        (8, 0x18, "UI", b"1.2.3"),
        (8, 0x20, "DA", b"20260702"),
        (8, 0x60, "CS", b"CT"),
        (8, 0x90, "PN", "Weiß^Eva^^Dr".as_bytes()),
        (8, 0x1030, "LO", b"Chest"),
        (8, 0x1032, "SQ", &item),
        (8, 0x1050, "PN", b"One^A\\Two^B"),
        (0x10, 0x10, "PN", "Example^Ann=例^安".as_bytes()),
        (0x10, 0x20, "LO", b"EX-1"),
        (0x20, 0xD, "UI", b"1.2.3.4"),
    ])
}

/// One page with a word on it.
pub fn pdf(word: &str) -> Vec<u8> {
    let drawn = format!("BT /F 24 Tf 40 80 Td ({word}) Tj ET");
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_owned(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 150]/Contents 4 0 R/Resources<</Font<</F \
         <</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>"
            .to_owned(),
        format!("<</Length {}>>stream\n{drawn}\nendstream", drawn.len()),
    ];
    let mut out = "%PDF-1.4\n".to_owned();
    let mut places = String::new();
    for (i, object) in objects.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("xref\n0 5\n0000000000 65535 f \n{places}");
    out += &format!("trailer<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
    out.into_bytes()
}
