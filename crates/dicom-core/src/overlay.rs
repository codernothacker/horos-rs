//! Overlay planes in groups 6000 to 601E, PS3.3 C.9.2.

use std::sync::Arc;

use dicom_core::Tag;

use crate::attrs::{Attr, Obj, need_uint, numbers, text, uint};
use crate::codec::{Decoded, Samples};
use crate::error::{DicomError, Result};
use crate::image::ImageInfo;

/// One bitmap to draw over a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    /// 0x6000, 0x6002 and so on.
    pub group: u16,
    pub label: Option<String>,
    pub description: Option<String>,
    /// True for a region of interest, false for graphics.
    pub is_roi: bool,
    pub width: u32,
    pub height: u32,
    /// Image column under the first overlay column, counted from 0. It can be
    /// negative, and the overlay can extend past the image.
    pub origin_column: i32,
    /// Image row under the first overlay row, counted from 0.
    pub origin_row: i32,
    /// Row-major, one byte per pixel, 0 or 1.
    pub mask: Arc<[u8]>,
}

struct Plane {
    group: u16,
    rows: u32,
    columns: u32,
    /// Bit of the pixel cell for overlays stored inside the pixel data.
    embedded_bit: Option<u32>,
}

fn planes(obj: &Obj) -> impl Iterator<Item = Result<Plane>> + '_ {
    (0x6000..=0x601Eu16).step_by(2).filter_map(|group| {
        let attr = |element, name| Attr(Tag(group, element), name);
        let has_data = obj.get(Tag(group, 0x3000)).is_some();
        let bit = uint(obj, attr(0x0102, "OverlayBitPosition")).ok().flatten();
        let embedded_bit = bit.filter(|_| !has_data);
        if !has_data && (embedded_bit.is_none() || obj.get(Tag(group, 0x0010)).is_none()) {
            return None;
        }
        Some((|| {
            Ok(Plane {
                group,
                rows: need_uint(obj, attr(0x0010, "OverlayRows"))?,
                columns: need_uint(obj, attr(0x0011, "OverlayColumns"))?,
                embedded_bit,
            })
        })())
    })
}

pub(crate) fn has_embedded(obj: &Obj) -> bool {
    planes(obj).any(|p| p.is_ok_and(|p| p.embedded_bit.is_some()))
}

/// Overlays that apply to `frame`. `cells` is the undecoded frame, needed only
/// for overlays kept in unused bits of the pixel data.
pub(crate) fn read(
    obj: &Obj,
    frame: u32,
    image: &ImageInfo,
    cells: Option<&Decoded>,
) -> Result<Vec<Overlay>> {
    let mut out = Vec::new();
    for plane in planes(obj) {
        let plane = plane?;
        let attr = |element, name| Attr(Tag(plane.group, element), name);
        if plane.rows > 65_535 || plane.columns > 65_535 {
            return Err(attr(0x0010, "OverlayRows").invalid(plane.rows.max(plane.columns)));
        }
        let pixels = u64::from(plane.rows) * u64::from(plane.columns);
        // Without a frame count the overlay belongs to every frame.
        let index = match uint(obj, attr(0x0015, "NumberOfFramesInOverlay"))? {
            None => 0,
            Some(count) => {
                let first = uint(obj, attr(0x0051, "ImageFrameOrigin"))?
                    .unwrap_or(1)
                    .max(1)
                    - 1;
                match frame.checked_sub(first).filter(|i| *i < count) {
                    Some(i) => i,
                    None => continue,
                }
            }
        };
        let mask = if let Some(bit) = plane.embedded_bit {
            let same_size = (plane.rows, plane.columns) == (image.rows, image.columns);
            let stored = image.high_bit + 1 - image.bits_stored..=image.high_bit;
            if bit >= image.bits_allocated || !same_size || stored.contains(&bit) {
                return Err(attr(0x0102, "OverlayBitPosition").invalid(bit));
            }
            match cells.map(|c| &c.samples) {
                Some(Samples::U8(v)) => v.iter().map(|c| c >> bit & 1).collect(),
                Some(Samples::U16(v)) => v.iter().map(|c| (c >> bit & 1) as u8).collect(),
                Some(Samples::U32(v)) => v.iter().map(|c| (c >> bit & 1) as u8).collect(),
                None => {
                    return Err(DicomError::Unsupported(
                        "overlay inside compressed pixel data".into(),
                    ));
                }
            }
        } else {
            let data = attr(0x3000, "OverlayData");
            let bytes = obj
                .get(data.0)
                .and_then(|e| e.to_bytes().ok())
                .ok_or_else(|| data.missing())?;
            let first = pixels * u64::from(index);
            let needed = (first + pixels).div_ceil(8);
            if needed > bytes.len() as u64 {
                return Err(DicomError::Truncated {
                    needed,
                    available: bytes.len() as u64,
                });
            }
            (first..first + pixels)
                .map(|i| bytes[(i / 8) as usize] >> (i % 8) & 1)
                .collect()
        };
        // Row first, then column, counted from 1. Signed even if the VR is not.
        let origin = attr(0x0050, "OverlayOrigin");
        let (row, column) = match numbers(obj, origin)?.as_deref() {
            None => (1, 1),
            Some([row, column]) => (*row as i32 as i16, *column as i32 as i16),
            Some(other) => return Err(origin.invalid(format!("{other:?}"))),
        };
        out.push(Overlay {
            group: plane.group,
            label: text(obj, attr(0x1500, "OverlayLabel")),
            description: text(obj, attr(0x0022, "OverlayDescription")),
            is_roi: text(obj, attr(0x0040, "OverlayType")).as_deref() == Some("R"),
            width: plane.columns,
            height: plane.rows,
            origin_column: i32::from(column) - 1,
            origin_row: i32::from(row) - 1,
            mask,
        });
    }
    Ok(out)
}
