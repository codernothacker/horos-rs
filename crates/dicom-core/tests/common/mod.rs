//! A small DICOM writer, independent of the code under test.
#![allow(dead_code)]

use std::ffi::c_int;

use turbojpeg_sys as tj;

pub const IMPLICIT: &str = "1.2.840.10008.1.2";
pub const EXPLICIT: &str = "1.2.840.10008.1.2.1";
pub const DEFLATED: &str = "1.2.840.10008.1.2.1.99";
pub const BIG_ENDIAN: &str = "1.2.840.10008.1.2.2";
pub const RLE: &str = "1.2.840.10008.1.2.5";
pub const JPEG_BASELINE: &str = "1.2.840.10008.1.2.4.50";
pub const JPEG_EXTENDED: &str = "1.2.840.10008.1.2.4.51";
pub const JPEG_LOSSLESS: &str = "1.2.840.10008.1.2.4.70";
pub const JPEG_LS: &str = "1.2.840.10008.1.2.4.80";
pub const JPEG_2000: &str = "1.2.840.10008.1.2.4.90";

#[derive(Clone)]
pub enum Value {
    Text(String),
    U16(Vec<u16>),
    Bytes(Vec<u8>),
    Items(Vec<DataSet>),
    Fragments(Vec<u32>, Vec<Vec<u8>>),
    /// Written as it is, header included.
    Raw(Vec<u8>),
}

#[derive(Clone, Default)]
pub struct DataSet(pub Vec<(u32, &'static str, Value)>);

impl DataSet {
    /// Add an element, or replace it.
    pub fn put(mut self, tag: u32, vr: &'static str, value: Value) -> Self {
        self.0.retain(|e| e.0 != tag);
        self.0.push((tag, vr, value));
        self.0.sort_by_key(|e| e.0);
        self
    }
    pub fn text(self, tag: u32, vr: &'static str, value: &str) -> Self {
        self.put(tag, vr, Value::Text(value.into()))
    }
    pub fn us(self, tag: u32, value: u16) -> Self {
        self.put(tag, "US", Value::U16(vec![value]))
    }
    pub fn seq(self, tag: u32, items: Vec<DataSet>) -> Self {
        self.put(tag, "SQ", Value::Items(items))
    }
    pub fn without(mut self, tag: u32) -> Self {
        self.0.retain(|e| e.0 != tag);
        self
    }
    pub fn fragments(self, table: Vec<u32>, fragments: Vec<Vec<u8>>) -> Self {
        self.put(0x7FE0_0010, "OB", Value::Fragments(table, fragments))
    }

    fn encode(&self, implicit: bool, big: bool, out: &mut Vec<u8>) {
        let u16b = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let u32b = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let tag_bytes = |tag: u32| [u16b((tag >> 16) as u16), u16b(tag as u16)].concat();
        for (tag, vr, value) in &self.0 {
            let mut body = Vec::new();
            let mut len = None;
            match value {
                Value::Raw(bytes) => {
                    out.extend(bytes);
                    continue;
                }
                Value::Text(s) => {
                    body.extend(s.as_bytes());
                    if body.len() % 2 == 1 {
                        body.push(if *vr == "UI" { 0 } else { b' ' });
                    }
                }
                Value::U16(v) => v.iter().for_each(|v| body.extend(u16b(*v))),
                Value::Bytes(b) => {
                    body.extend(b);
                    if body.len() % 2 == 1 {
                        body.push(0);
                    }
                }
                // One item of each length form.
                Value::Items(items) => {
                    len = Some(u32::MAX);
                    for (i, item) in items.iter().enumerate() {
                        let mut inner = Vec::new();
                        item.encode(implicit, big, &mut inner);
                        body.extend(tag_bytes(0xFFFE_E000));
                        if i % 2 == 0 {
                            body.extend(u32b(inner.len() as u32));
                            body.extend(inner);
                        } else {
                            body.extend(u32b(u32::MAX));
                            body.extend(inner);
                            body.extend(tag_bytes(0xFFFE_E00D));
                            body.extend(u32b(0));
                        }
                    }
                    body.extend(tag_bytes(0xFFFE_E0DD));
                    body.extend(u32b(0));
                }
                Value::Fragments(table, fragments) => {
                    len = Some(u32::MAX);
                    let table = table.iter().flat_map(|v| v.to_le_bytes()).collect();
                    for f in std::iter::once(&table).chain(fragments) {
                        body.extend(tag_bytes(0xFFFE_E000));
                        body.extend(u32b(f.len().next_multiple_of(2) as u32));
                        body.extend(f);
                        if f.len() % 2 == 1 {
                            body.push(0);
                        }
                    }
                    body.extend(tag_bytes(0xFFFE_E0DD));
                    body.extend(u32b(0));
                }
            }
            let len = len.unwrap_or(body.len() as u32);
            out.extend(tag_bytes(*tag));
            if implicit {
                out.extend(u32b(len));
            } else {
                out.extend(vr.as_bytes());
                if ["OB", "OW", "OF", "OD", "SQ", "UN", "UR", "UT"].contains(vr) {
                    out.extend([0, 0]);
                    out.extend(u32b(len));
                } else {
                    out.extend(u16b(len as u16));
                }
            }
            out.extend(body);
        }
    }

    pub fn file(&self, transfer_syntax: &str) -> Vec<u8> {
        let mut out = vec![0; 128];
        out.extend(b"DICM");
        DataSet::default()
            .text(0x0002_0010, "UI", transfer_syntax)
            .encode(false, false, &mut out);
        let mut body = Vec::new();
        self.encode(
            transfer_syntax == IMPLICIT,
            transfer_syntax == BIG_ENDIAN,
            &mut body,
        );
        if transfer_syntax == DEFLATED {
            use std::io::Write;
            let mut e = flate2::write::DeflateEncoder::new(&mut out, Default::default());
            e.write_all(&body).unwrap();
            e.finish().unwrap();
        } else {
            out.extend(body);
        }
        out
    }
}

/// Grayscale image header with 16 bits allocated.
pub fn gray16(rows: u16, columns: u16, stored: u16, signed: bool) -> DataSet {
    DataSet::default()
        .us(0x0028_0002, 1)
        .text(0x0028_0004, "CS", "MONOCHROME2")
        .us(0x0028_0010, rows)
        .us(0x0028_0011, columns)
        .us(0x0028_0100, 16)
        .us(0x0028_0101, stored)
        .us(0x0028_0102, stored - 1)
        .us(0x0028_0103, u16::from(signed))
}

pub fn color8(rows: u16, columns: u16, photometric: &str, planar: u16) -> DataSet {
    gray16(rows, columns, 8, false)
        .us(0x0028_0002, 3)
        .text(0x0028_0004, "CS", photometric)
        .us(0x0028_0006, planar)
        .us(0x0028_0100, 8)
}

pub fn words(values: &[u16]) -> Value {
    Value::U16(values.to_vec())
}

pub fn le_bytes(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn plane(set: DataSet, position: &str, orientation: &str, spacing: &str) -> DataSet {
    set.text(0x0020_0032, "DS", position)
        .text(0x0020_0037, "DS", orientation)
        .text(0x0028_0030, "DS", spacing)
}

pub const AXIAL: &str = "1\\0\\0\\0\\1\\0";

/// RLE frame: byte planes given in segment order, written as literals or runs.
pub fn rle_frame(segments: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0u8; 64];
    out[..4].copy_from_slice(&(segments.len() as u32).to_le_bytes());
    for (i, segment) in segments.iter().enumerate() {
        let start = out.len() as u32;
        out[4 + i * 4..8 + i * 4].copy_from_slice(&start.to_le_bytes());
        for chunk in segment.chunks(100) {
            if chunk.len() > 1 && chunk.iter().all(|b| *b == chunk[0]) {
                out.push((1 - chunk.len() as i32) as i8 as u8);
                out.push(chunk[0]);
            } else {
                out.push(chunk.len() as u8 - 1);
                out.extend(chunk);
            }
        }
        if out.len() % 2 == 1 {
            out.push(0x80);
        }
    }
    out
}

pub enum JpegKind {
    Lossy(i32),
    Lossless(i32),
}

/// Encode with libjpeg-turbo. `precision` picks the 8, 12 or 16-bit encoder.
pub fn jpeg(
    samples: &[u16],
    width: usize,
    components: usize,
    precision: i32,
    kind: JpegKind,
) -> Vec<u8> {
    let height = samples.len() / width / components;
    let format = if components == 1 {
        tj::TJPF_TJPF_GRAY
    } else {
        tj::TJPF_TJPF_RGB
    } as c_int;
    let (w, h) = (width as c_int, height as c_int);
    let mut out = std::ptr::null_mut();
    let mut len = 0;
    unsafe {
        let handle = tj::tj3Init(tj::TJINIT_TJINIT_COMPRESS as c_int);
        let set = |p: tj::TJPARAM, v| assert_eq!(tj::tj3Set(handle, p as c_int, v), 0);
        match kind {
            JpegKind::Lossy(quality) => {
                set(tj::TJPARAM_TJPARAM_QUALITY, quality);
                let sampling = if components == 1 {
                    tj::TJSAMP_TJSAMP_GRAY
                } else {
                    tj::TJSAMP_TJSAMP_422
                };
                set(tj::TJPARAM_TJPARAM_SUBSAMP, sampling as c_int);
            }
            JpegKind::Lossless(predictor) => {
                set(tj::TJPARAM_TJPARAM_LOSSLESS, 1);
                set(tj::TJPARAM_TJPARAM_LOSSLESSPSV, predictor);
                set(tj::TJPARAM_TJPARAM_PRECISION, precision);
            }
        }
        let status = if precision <= 8 {
            let v: Vec<u8> = samples.iter().map(|v| *v as u8).collect();
            tj::tj3Compress8(handle, v.as_ptr(), w, 0, h, format, &mut out, &mut len)
        } else if precision <= 12 {
            let v: Vec<i16> = samples.iter().map(|v| *v as i16).collect();
            tj::tj3Compress12(handle, v.as_ptr(), w, 0, h, format, &mut out, &mut len)
        } else {
            tj::tj3Compress16(
                handle,
                samples.as_ptr(),
                w,
                0,
                h,
                format,
                &mut out,
                &mut len,
            )
        };
        let message = std::ffi::CStr::from_ptr(tj::tj3GetErrorStr(handle));
        assert_eq!(status, 0, "{message:?}");
        let bytes = std::slice::from_raw_parts(out, len as usize).to_vec();
        tj::tj3Free(out.cast());
        tj::tj3Destroy(handle);
        bytes
    }
}

/// A smooth ramp with some texture, up to `max`.
pub fn ramp(width: usize, height: usize, max: u16) -> Vec<u16> {
    (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let v = (x * 3 + y * 5) as f64 / ((width * 3 + height * 5) as f64);
            (v * f64::from(max)) as u16 ^ u16::from(x % 7 == 3)
        })
        .collect()
}
