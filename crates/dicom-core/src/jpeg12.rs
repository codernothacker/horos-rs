// The libjpeg-turbo calls and the scan header repair are adapted from
// Ruthos64 (https://github.com/Ruthos/Ruthos64), crates/ruthos-dicom/src/jpeg.rs,
// Copyright The Ruthos contributors, LGPL-3.0-only. Changed here: 12-bit only,
// sizes checked by the caller, damaged streams are errors, colours are left as
// they are in the stream.

//! 12-bit DCT JPEG (JPEG Extended, process 2 and 4) through libjpeg-turbo.

use std::ffi::{CStr, c_int};
use std::ops::Range;

use turbojpeg_sys as tj;

use crate::error::{DicomError, Result};

const CODEC: &str = "JPEG 12-bit";

struct Handle(tj::tjhandle);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle came from tj3Init, is not null and is destroyed once.
        unsafe { tj::tj3Destroy(self.0) };
    }
}

impl Handle {
    fn message(&self) -> String {
        // SAFETY: tj3GetErrorStr returns null or a NUL-terminated string that
        // stays valid until the next call on this handle.
        unsafe {
            let text = tj::tj3GetErrorStr(self.0);
            if text.is_null() {
                return "unknown error".into();
            }
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    }

    fn get(&self, parameter: tj::TJPARAM) -> c_int {
        // SAFETY: the handle is valid.
        unsafe { tj::tj3Get(self.0, parameter as c_int) }
    }
}

/// Decode a 12-bit stream of exactly `width` x `height`, with one component or
/// with three that [`raw_colour`] has marked to be left alone. Subsampled
/// components are brought to full size, and the result is by pixel.
pub(crate) fn decode(data: &[u8], width: u32, height: u32, components: u32) -> Result<Vec<u16>> {
    let (space, format) = match components {
        1 => (tj::TJCS_TJCS_GRAY, tj::TJPF_TJPF_GRAY),
        3 => (tj::TJCS_TJCS_RGB, tj::TJPF_TJPF_RGB),
        _ => return Err(DicomError::codec(CODEC, "unexpected image layout")),
    };
    // SAFETY: tj3Init has no preconditions; the result is checked below.
    let raw = unsafe { tj::tj3Init(tj::TJINIT_TJINIT_DECOMPRESS as c_int) };
    if raw.is_null() {
        return Err(DicomError::codec(CODEC, "could not start the decoder"));
    }
    let handle = Handle(raw);
    // SAFETY: `data` is readable for its whole length.
    let status = unsafe { tj::tj3DecompressHeader(handle.0, data.as_ptr(), data.len() as _) };
    if status != 0 {
        return Err(DicomError::codec(CODEC, handle.message()));
    }
    let size = (
        handle.get(tj::TJPARAM_TJPARAM_JPEGWIDTH),
        handle.get(tj::TJPARAM_TJPARAM_JPEGHEIGHT),
    );
    if (i64::from(size.0), i64::from(size.1)) != (i64::from(width), i64::from(height))
        || handle.get(tj::TJPARAM_TJPARAM_PRECISION) != 12
        || handle.get(tj::TJPARAM_TJPARAM_COLORSPACE) != space as c_int
    {
        return Err(DicomError::codec(CODEC, "unexpected image layout"));
    }
    let mut out = vec![0i16; width as usize * height as usize * components as usize];
    // SAFETY: with pitch 0 the library writes width * height pixels of one
    // sample for the gray format and three for RGB, which is the length of
    // `out`. The library read
    // width and height from the same `data` and they were compared above.
    let status = unsafe {
        tj::tj3Decompress12(
            handle.0,
            data.as_ptr(),
            data.len() as _,
            out.as_mut_ptr(),
            0,
            format as c_int,
        )
    };
    if status != 0 {
        // Warnings also give a non-zero status. Stray bytes before a marker do
        // no harm; anything else means that part of the image is missing.
        let message = handle.message();
        if !message.contains("extraneous bytes before marker") {
            return Err(DicomError::codec(CODEC, message));
        }
    }
    Ok(out.into_iter().map(|v| v as u16).collect())
}

/// The same stream with an Adobe marker that says "not transformed" in place of
/// every marker that names a colour space. The library then gives the
/// components as they are stored, and the caller decides what they mean.
pub(crate) fn raw_colour(data: &[u8]) -> Option<Vec<u8>> {
    const RAW: &[u8] = b"\xFF\xD8\xFF\xEE\x00\x0EAdobe\x00\x64\0\0\0\0\0";
    let mut out = Vec::with_capacity(data.len() + RAW.len());
    out.extend_from_slice(RAW);
    let mut at = 2;
    loop {
        let (code, body) = segment(data, at)?;
        match code {
            0xDA => break,
            0xE0 | 0xEE => {}
            _ => out.extend_from_slice(&data[at..body.end]),
        }
        at = body.end;
    }
    out.extend_from_slice(&data[at..]);
    Some(out)
}

/// The second byte of the marker at `at`, and the offset after it. Any number
/// of FF bytes may stand before it.
fn marker(data: &[u8], mut at: usize) -> Option<(u8, usize)> {
    if *data.get(at)? != 0xFF {
        return None;
    }
    while *data.get(at)? == 0xFF {
        at += 1;
    }
    Some((data[at], at + 1))
}

/// A marker that has parameters, and where these are.
fn segment(data: &[u8], at: usize) -> Option<(u8, Range<usize>)> {
    let (code, at) = marker(data, at)?;
    let len = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let body = at + 2..at + len.max(2);
    (body.end <= data.len()).then_some((code, body))
}

/// The components of every scan up to the end marker, in order. The library
/// does not complain about a component that never comes; it paints it gray.
pub(crate) fn scanned_components(data: &[u8]) -> Option<Vec<u8>> {
    let mut found = Vec::new();
    let mut at = 2;
    while marker(data, at)?.0 != 0xD9 {
        let (code, body) = segment(data, at)?;
        at = body.end;
        if code != 0xDA {
            continue;
        }
        let (count, components) = data[body].split_first()?;
        let components = components.as_chunks::<2>().0.iter().map(|c| c[0]);
        found.extend(components.take(usize::from(*count)));
        // Inside coded data FF comes only before 00 or as a restart marker.
        at += data[at..]
            .windows(2)
            .position(|w| w[0] == 0xFF && !matches!(w[1], 0 | 0xD0..=0xD7 | 0xFF))?;
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_are_listed() {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xFE, 0, 4, 0xFF, 0xD9];
        // Fill bytes before a marker, a stuffed byte and a restart marker.
        data.extend([0xFF, 0xFF, 0xDA, 0, 8, 1, 7, 0, 0, 63, 0]);
        data.extend([1, 0xFF, 0, 2, 0xFF, 0xD0, 3]);
        data.extend([0xFF, 0xDA, 0, 10, 2, 8, 0, 9, 0, 0, 63, 0, 5]);
        data.extend([0xFF, 0xFF, 0xD9]);
        assert_eq!(scanned_components(&data), Some(vec![7, 8, 9]));
        for n in 0..data.len() {
            assert_eq!(scanned_components(&data[..n]), None, "{n}");
            let _ = raw_colour(&data[..n]);
        }
    }
}
