// The libjpeg-turbo calls and the scan header repair are adapted from
// Ruthos64 (https://github.com/Ruthos/Ruthos64), crates/ruthos-dicom/src/jpeg.rs,
// Copyright The Ruthos contributors, LGPL-3.0-only. Changed here: 12-bit
// grayscale only, sizes checked by the caller, damaged streams are errors.

//! 12-bit DCT JPEG (JPEG Extended, process 2 and 4) through libjpeg-turbo.

use std::ffi::{CStr, c_int};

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

/// Decode a one-component 12-bit stream of exactly `width` x `height`.
pub(crate) fn decode(data: &[u8], width: u32, height: u32) -> Result<Vec<u16>> {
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
        || handle.get(tj::TJPARAM_TJPARAM_COLORSPACE) != tj::TJCS_TJCS_GRAY as c_int
    {
        return Err(DicomError::codec(CODEC, "unexpected image layout"));
    }
    let mut out = vec![0i16; width as usize * height as usize];
    // SAFETY: with pitch 0 and a gray pixel format the library writes
    // width * height samples, which is the length of `out`. The library read
    // width and height from the same `data` and they were compared above.
    let status = unsafe {
        tj::tj3Decompress12(
            handle.0,
            data.as_ptr(),
            data.len() as _,
            out.as_mut_ptr(),
            0,
            tj::TJPF_TJPF_GRAY as c_int,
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
