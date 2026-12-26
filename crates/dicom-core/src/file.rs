use std::io::{Cursor, Read, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dicom_object::InMemDicomObject;
use dicom_transfer_syntax_registry::entries;
use viewer_types::{Frame, VoiFunction};

use crate::attrs::{self, Obj, items};
use crate::bounded::{self, BoundedError, Encoding};
use crate::codec::{self, Codec, Decoded};
use crate::error::{DicomError, Result, contain};
use crate::image::{FrameInfo, ImageInfo, Photometric, VoiLutFunction};
use crate::layout::{Fragment, PixelLayout, ReadSeek, SampleKind, Walker};
use crate::lut::{ModalityLut, Palette};
use crate::overlay::{self, Overlay};
use crate::pixel::{self, StoredFrame};
use crate::shutter::Shutter;
use crate::stream::EncodedStream;
use crate::suv::{self, LocalTime, SuvError, SuvFactor};
use crate::text::{self, CharacterSets};
use crate::ultrasound::UsRegion;

/// Data sets that are compressed as a whole. Beside the usual one these are
/// JPIP, whose images are elsewhere.
pub(crate) const DEFLATED: [&str; 3] = [
    "1.2.840.10008.1.2.1.99",
    "1.2.840.10008.1.2.4.95",
    "1.2.840.10008.1.2.4.205",
];
/// Largest number of frames, when there are at least as many bytes of them.
const MAX_FRAMES: u64 = 1 << 20;
/// Number of frames that is not questioned.
const FEW_FRAMES: u64 = 1 << 12;
/// Largest number of encoded bytes read for one frame.
pub(crate) const MAX_FRAME_BYTES: u64 = 1 << 31;

/// Header fields that apply to the whole file. Text is `None` when absent or
/// empty. Everything else is in [`DicomFile::data_set`].
#[derive(Clone, Debug)]
pub struct Metadata {
    pub transfer_syntax_uid: String,
    pub sop_class_uid: Option<String>,
    pub sop_instance_uid: Option<String>,
    pub study_instance_uid: Option<String>,
    pub series_instance_uid: Option<String>,
    pub frame_of_reference_uid: Option<String>,
    pub modality: Option<String>,
    pub patient_name: Option<String>,
    pub patient_id: Option<String>,
    pub patient_birth_date: Option<String>,
    pub patient_sex: Option<String>,
    pub accession_number: Option<String>,
    pub study_date: Option<String>,
    pub study_time: Option<String>,
    pub study_description: Option<String>,
    pub series_description: Option<String>,
    pub series_number: Option<i32>,
    pub instance_number: Option<i32>,
    /// Units (0054,1001) of PET images, such as `BQML`.
    pub units: Option<String>,
    /// Estimated Radiographic Magnification Factor. It is not applied to the
    /// pixel spacing.
    pub magnification: Option<f64>,
    /// `L`, `R` or `B` for both: which of a pair of organs or limbs it shows.
    pub laterality: Option<char>,
    /// How a projection was taken, such as `CC` or `AP`: a short code, or the words of the file.
    pub projection: Option<String>,
    /// Something was lost when the image was compressed, now or before: the file says so, or
    /// its transfer syntax always loses something.
    pub lossy: bool,
    /// Lossy Image Compression Ratio, when there is a single one.
    pub lossy_ratio: Option<f64>,
    /// The file has a Modality LUT Sequence, which is used instead of the
    /// rescale slope and intercept.
    pub has_modality_lut: bool,
    /// `None` when the file has no image or its description is not usable;
    /// [`DicomFile::image`] gives the reason.
    pub image: Option<ImageInfo>,
}

enum Source {
    Path(PathBuf),
    Memory(Arc<[u8]>),
    /// Not an `Arc<[u8]>`, which would need a copy.
    Inflated(Arc<Vec<u8>>),
}

/// Inflated bytes that a stream can hold on to.
struct Shared(Arc<Vec<u8>>);

impl AsRef<[u8]> for Shared {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// An open DICOM file. The header is in memory; pixel data stays on disk and
/// each frame is read and decoded when asked for.
pub struct DicomFile {
    source: Source,
    metadata: Metadata,
    data_set: Obj,
    big_endian: bool,
    pixels: Option<PixelLayout>,
}

impl DicomFile {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Self::load(&mut file, len, || Source::Path(path.to_owned()))
    }

    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self> {
        let bytes: Arc<[u8]> = bytes.into();
        let mut cursor = Cursor::new(Arc::clone(&bytes));
        Self::load(&mut cursor, bytes.len() as u64, || Source::Memory(bytes))
    }

    fn load(reader: &mut dyn ReadSeek, len: u64, source: impl FnOnce() -> Source) -> Result<Self> {
        let (uid, start) = locate_data_set(reader, len)?;
        if DEFLATED.contains(&uid.as_str()) {
            reader.seek(SeekFrom::Start(start))?;
            let limit = bounded::inflated_limit(len.saturating_sub(start));
            let bytes = bounded::inflate_file(reader, limit).map_err(|e| match e {
                BoundedError::TooLarge => DicomError::TooLarge {
                    needed: limit + 1,
                    limit,
                },
                e => e.into(),
            })?;
            let len = bytes.len() as u64;
            let mut file = Self::parse(&mut Cursor::new(&bytes), 0, len, uid)?;
            file.source = Source::Inflated(Arc::new(bytes));
            return Ok(file);
        }
        let mut file = Self::parse(reader, start, len, uid)?;
        file.source = source();
        Ok(file)
    }

    fn parse(reader: &mut dyn ReadSeek, start: u64, len: u64, uid: String) -> Result<Self> {
        // GE private: implicit VR data set with big-endian pixels.
        if uid == "1.2.840.113619.5.2" {
            return Err(DicomError::UnsupportedTransferSyntax(uid));
        }
        let encoding = Encoding::of(&uid);
        let layout = Walker::new(reader, start, len)?.data_set(encoding)?;
        let mut bytes = Vec::new();
        for range in layout.keep {
            read_range(reader, &range, &mut bytes)?;
        }
        let sets = layout
            .character_set
            .and_then(|r| CharacterSets::take_over(bytes.get_mut(r)?));
        let ts = match encoding {
            Encoding::ImplicitLe => entries::IMPLICIT_VR_LITTLE_ENDIAN.erased(),
            Encoding::ExplicitLe => entries::EXPLICIT_VR_LITTLE_ENDIAN.erased(),
            Encoding::ExplicitBe => entries::EXPLICIT_VR_BIG_ENDIAN.erased(),
        };
        let all = 0..bytes.len() as u64;
        let data_set = bounded::read_object(&mut Cursor::new(&bytes), all, &ts)?;
        drop(bytes);
        let data_set = contain("data set", || Ok(text::repair(data_set, sets.as_ref())))?;
        let image = read_image(&data_set, layout.pixels.as_ref()).ok();
        Ok(Self {
            source: Source::Inflated(Arc::default()), // set by the caller
            metadata: metadata(&data_set, uid, image),
            data_set,
            big_endian: encoding == Encoding::ExplicitBe,
            pixels: layout.pixels,
        })
    }

    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Every attribute before the pixel data. Private elements stored as UN
    /// with undefined length are left out.
    pub fn data_set(&self) -> &InMemDicomObject {
        &self.data_set
    }

    /// How the frames are stored, or why they cannot be read.
    pub fn image(&self) -> Result<ImageInfo> {
        if let Some(image) = self.metadata.image {
            return Ok(image);
        }
        read_image(&self.data_set, self.pixels.as_ref())
    }

    /// Number of frames, 0 when there is no usable image.
    pub fn frame_count(&self) -> u32 {
        self.metadata.image.map_or(0, |i| i.frames)
    }

    /// Geometry, rescale and window of one frame, without decoding it.
    pub fn frame_info(&self, frame: u32) -> Result<FrameInfo> {
        let image = self.checked_image(frame)?;
        FrameInfo::read(&self.data_set, frame, &image)
    }

    /// Read and decode one frame.
    pub fn decode_frame(&self, frame: u32) -> Result<Frame> {
        let image = self.checked_image(frame)?;
        let info = self.frame_info(frame)?;
        let pixels = match self.float_bytes(frame, &image)? {
            Some((bytes, double)) => pixel::float_values(&bytes, double, &info.rescale),
            None => {
                let tables = pixel::Tables {
                    rescale: info.rescale,
                    modality: ModalityLut::read(&self.data_set, image.signed)?,
                    palette: (image.photometric == Photometric::Palette)
                        .then(|| Palette::read(&self.data_set, image.signed))
                        .transpose()?,
                };
                let decoded = self.decode_samples(frame, &image)?;
                pixel::to_pixels(&decoded, &image, &tables)?
            }
        };
        let (default_window, voi_function) = match info.voi_function {
            VoiLutFunction::Supported(f) => (info.window, f),
            VoiLutFunction::Unsupported(_) => (None, VoiFunction::Linear),
        };
        Ok(Frame {
            width: image.columns,
            height: image.rows,
            pixels,
            inverted: image.photometric == Photometric::Monochrome1,
            geometry: info.geometry.ok(),
            pixel_spacing: info.spacing.map(|s| [s.column, s.row]),
            default_window,
            voi_function,
            voi_lut: info.voi_luts.into_iter().next(),
        })
    }

    /// Read and decompress one frame without interpreting the values: no
    /// rescale, modality LUT, palette, colour conversion or VOI. Floating
    /// point pixel data is never compressed and gives an error.
    pub fn decode_stored(&self, frame: u32) -> Result<StoredFrame> {
        let image = self.checked_image(frame)?;
        if sample_kind(self.pixels.as_ref()) != Some(SampleKind::Integer) {
            return Err(DicomError::Unsupported(
                "floating point pixel data as stored integers".into(),
            ));
        }
        let decoded = self.decode_samples(frame, &image)?;
        pixel::to_stored(&decoded, &image, overlay::has_embedded(&self.data_set))
    }

    /// Overlay planes for one frame. They are never burnt into the pixels.
    pub fn overlays(&self, frame: u32) -> Result<Vec<Overlay>> {
        let image = self.checked_image(frame)?;
        let native = matches!(
            self.pixels,
            Some(PixelLayout::Native {
                kind: SampleKind::Integer,
                ..
            })
        );
        let cells = (native && overlay::has_embedded(&self.data_set))
            .then(|| self.decode_samples(frame, &image))
            .transpose()?;
        overlay::read(&self.data_set, frame, &image, cells.as_ref())
    }

    /// What is to be covered around the part of a frame that is of interest. A shutter that is a
    /// bitmap is one of [`Self::overlays`] too, and must not be drawn as an overlay.
    pub fn shutter(&self, frame: u32) -> Result<Option<Shutter>> {
        Shutter::read(&self.data_set, frame, &|| self.overlays(frame))
    }

    /// Every ultrasound region, in file order; empty for other images. Each has
    /// its own scale, so none of them is in [`Frame::pixel_spacing`]. Use
    /// [`crate::us_region_at`] to find the one for a pixel.
    pub fn us_regions(&self) -> Vec<UsRegion> {
        UsRegion::read_all(&self.data_set)
    }

    /// Factor from modality values to SUVbw, with decay counted to the start
    /// of the series.
    pub fn suv_factor(&self) -> Result<SuvFactor, SuvError> {
        suv::factor(&self.data_set, None)
    }

    /// As [`Self::suv_factor`], with decay counted to the given scan start.
    pub fn suv_factor_at(&self, scan_start: LocalTime) -> Result<SuvFactor, SuvError> {
        suv::factor(&self.data_set, Some(scan_start))
    }

    /// When this image was acquired.
    pub fn acquisition_time(&self) -> Result<LocalTime, SuvError> {
        suv::acquisition_time(&self.data_set)
    }

    /// The compressed pixel data as it is, all fragments joined. For video,
    /// whose frames are not separate and cannot be decoded here.
    pub fn encoded_stream(&self) -> Result<EncodedStream> {
        let Some(PixelLayout::Encapsulated {
            fragments,
            truncated,
            ..
        }) = &self.pixels
        else {
            return Err(DicomError::NoPixelData);
        };
        let source: Box<dyn ReadSeek + Send> = match &self.source {
            Source::Path(path) => Box::new(std::fs::File::open(path)?),
            Source::Memory(bytes) => Box::new(Cursor::new(Arc::clone(bytes))),
            Source::Inflated(bytes) => Box::new(Cursor::new(Shared(Arc::clone(bytes)))),
        };
        let declared = self
            .data_set
            .get(attrs::TOTAL_LENGTH.0)
            .and_then(|e| e.to_bytes().ok())
            .and_then(|b| Some(u64::from_le_bytes(b.as_ref().try_into().ok()?)));
        Ok(EncodedStream::new(source, fragments, *truncated, declared))
    }

    fn checked_image(&self, frame: u32) -> Result<ImageInfo> {
        let image = self.image().map_err(|e| match e {
            // JPIP: the format says why.
            DicomError::NoPixelData => Codec::from_uid(&self.metadata.transfer_syntax_uid)
                .err()
                .unwrap_or(e),
            e => e,
        })?;
        if frame >= image.frames {
            return Err(DicomError::FrameOutOfRange {
                frame,
                count: image.frames,
            });
        }
        Ok(image)
    }

    fn read(&self, ranges: &[Range<u64>]) -> Result<Vec<u8>> {
        let total = ranges.iter().map(|r| r.end - r.start).sum();
        if total > MAX_FRAME_BYTES {
            return Err(DicomError::TooLarge {
                needed: total,
                limit: MAX_FRAME_BYTES,
            });
        }
        let mut out = Vec::with_capacity(total as usize);
        let mut file;
        let mut cursor;
        let reader: &mut dyn ReadSeek = match &self.source {
            Source::Path(path) => {
                file = std::fs::File::open(path)?;
                &mut file
            }
            Source::Memory(bytes) => {
                cursor = Cursor::new(&bytes[..]);
                &mut cursor
            }
            Source::Inflated(bytes) => {
                cursor = Cursor::new(&bytes[..]);
                &mut cursor
            }
        };
        for range in ranges {
            read_range(reader, range, &mut out)?;
        }
        Ok(out)
    }

    /// Bytes of a native frame, little-endian, and the bit where it starts.
    fn native_bytes(&self, frame: u32, image: &ImageInfo) -> Result<(Vec<u8>, u32, bool)> {
        let Some(PixelLayout::Native {
            kind,
            offset,
            len,
            words,
        }) = &self.pixels
        else {
            return Err(DicomError::NoPixelData);
        };
        // YBR_FULL_422 is often declared for data that is not subsampled.
        let (full_bits, _) = pixel::native_frame_bits(image, 0, true);
        let full_422 = u128::from(full_bits) * u128::from(image.frames) <= u128::from(*len) * 8;
        let (bits, start) = pixel::native_frame_bits(image, frame, full_422);
        let end = start.saturating_add(bits).div_ceil(8);
        if end > *len {
            return Err(DicomError::Truncated {
                needed: end,
                available: *len,
            });
        }
        let first = start / 8;
        // Swapped units have to be read whole.
        let unit = match (self.big_endian, *kind) {
            (false, _) => 1,
            (true, SampleKind::Float32) => 4,
            (true, SampleKind::Float64) => 8,
            (true, SampleKind::Integer) if image.bits_allocated == 32 => 4,
            (true, SampleKind::Integer) if image.bits_allocated == 16 || *words => 2,
            (true, SampleKind::Integer) => 1,
        };
        let from = first / unit * unit;
        let to = end.next_multiple_of(unit).min(*len);
        let mut bytes = self.read(std::slice::from_ref(&(offset + from..offset + to)))?;
        if unit > 1 {
            bytes
                .chunks_exact_mut(unit as usize)
                .for_each(|c| c.reverse());
        }
        bytes.drain(..(first - from) as usize);
        Ok((bytes, (start % 8) as u32, full_422))
    }

    fn float_bytes(&self, frame: u32, image: &ImageInfo) -> Result<Option<(Vec<u8>, bool)>> {
        let double = match sample_kind(self.pixels.as_ref()) {
            Some(SampleKind::Float32) => false,
            Some(SampleKind::Float64) => true,
            _ => return Ok(None),
        };
        let (bytes, _, _) = self.native_bytes(frame, image)?;
        Ok(Some((bytes, double)))
    }

    fn decode_samples(&self, frame: u32, image: &ImageInfo) -> Result<Decoded> {
        let codec = Codec::from_uid(&self.metadata.transfer_syntax_uid)?;
        if image.photometric == Photometric::YbrPartial420 {
            return Err(pixel::partial_420());
        }
        match (&self.pixels, codec) {
            (None, _) => Err(DicomError::NoPixelData),
            (Some(PixelLayout::Native { .. }), None) => {
                let (bytes, bit, full_422) = self.native_bytes(frame, image)?;
                pixel::unpack_native(&bytes, bit, image, full_422)
            }
            (Some(PixelLayout::Native { .. }), Some(_)) => Err(DicomError::Unsupported(
                "native pixel data in a compressed transfer syntax".into(),
            )),
            (Some(PixelLayout::Encapsulated { .. }), None) => Err(DicomError::Unsupported(
                "encapsulated pixel data in a native transfer syntax".into(),
            )),
            (
                Some(PixelLayout::Encapsulated {
                    offsets,
                    fragments,
                    truncated,
                }),
                Some(codec),
            ) => {
                let range = self.fragments_of(frame, image.frames, offsets, fragments)?;
                // The last frame of a cut-off file may be incomplete.
                if *truncated && range.end == fragments.len() {
                    let available = fragments.iter().map(|f| u64::from(f.len)).sum();
                    return Err(DicomError::Truncated {
                        needed: available + 1,
                        available,
                    });
                }
                let ranges: Vec<_> = fragments[range]
                    .iter()
                    .map(|f| f.offset..f.offset + u64::from(f.len))
                    .collect();
                let bytes = self.read(&ranges)?;
                if codec == Codec::Uncompressed {
                    let (bits, _) = pixel::native_frame_bits(image, 0, false);
                    let needed = bits.div_ceil(8);
                    if (bytes.len() as u64) < needed {
                        return Err(DicomError::Truncated {
                            needed,
                            available: bytes.len() as u64,
                        });
                    }
                    return pixel::unpack_native(&bytes, 0, image, false);
                }
                codec::decode(codec, &bytes, image)
            }
        }
    }

    /// Which fragments hold a frame: by count, by offset table, or by the
    /// marker that starts each compressed image.
    fn fragments_of(
        &self,
        frame: u32,
        frames: u32,
        basic: &[u32],
        fragments: &[Fragment],
    ) -> Result<Range<usize>> {
        let (index, count) = (frame as usize, frames as usize);
        if fragments.is_empty() {
            return Err(DicomError::NoPixelData);
        }
        if count == 1 {
            return Ok(0..fragments.len());
        }
        if fragments.len() == count {
            return Ok(index..index + 1);
        }
        let by_offset = |offset: u64| {
            fragments
                .binary_search_by_key(&offset, |f| f.item_offset)
                .ok()
        };
        let table = |offsets: Vec<u64>| -> Option<Range<usize>> {
            if offsets.len() != count || offsets[0] != 0 {
                return None;
            }
            let start = by_offset(offsets[index])?;
            let end = match offsets.get(index + 1) {
                Some(next) => by_offset(*next)?,
                None => fragments.len(),
            };
            (start < end).then_some(start..end)
        };
        let extended = self
            .data_set
            .get(attrs::EXTENDED_OFFSET_TABLE.0)
            .and_then(|e| e.to_bytes().ok())
            .map(|b| {
                b.as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| u64::from_le_bytes(*b))
                    .collect()
            });
        if let Some(range) = extended.and_then(table) {
            return Ok(range);
        }
        if let Some(range) = table(basic.iter().map(|o| u64::from(*o)).collect()) {
            return Ok(range);
        }
        let starts: Vec<usize> = fragments
            .iter()
            .enumerate()
            .filter(|(_, f)| {
                f.magic[..3] == [0xFF, 0xD8, 0xFF] || f.magic == [0xFF, 0x4F, 0xFF, 0x51]
            })
            .map(|(i, _)| i)
            .collect();
        if starts.len() == count && starts[0] == 0 {
            let end = starts.get(index + 1).copied().unwrap_or(fragments.len());
            return Ok(starts[index]..end);
        }
        Err(DicomError::AmbiguousFragments {
            fragments: fragments.len(),
            frames,
        })
    }
}

fn read_image(data_set: &Obj, pixels: Option<&PixelLayout>) -> Result<ImageInfo> {
    let kind = sample_kind(pixels).ok_or(DicomError::NoPixelData)?;
    let image = ImageInfo::read(data_set, kind)?;
    // Callers make lists of the frames. There can be fewer than declared, when
    // the file was cut, but not many more than there are bytes.
    let bytes = pixels.map_or(0, |p| match p {
        PixelLayout::Native { len, .. } => *len,
        PixelLayout::Encapsulated { fragments, .. } => {
            fragments.iter().map(|f| u64::from(f.len)).sum()
        }
    });
    if u64::from(image.frames) > bytes.clamp(FEW_FRAMES, MAX_FRAMES) {
        return Err(attrs::NUMBER_OF_FRAMES.invalid(image.frames));
    }
    Ok(image)
}

fn sample_kind(pixels: Option<&PixelLayout>) -> Option<SampleKind> {
    pixels.map(|p| match p {
        PixelLayout::Native { kind, .. } => *kind,
        PixelLayout::Encapsulated { .. } => SampleKind::Integer,
    })
}

/// The caller has checked `range` against the size of the source.
fn read_range(reader: &mut dyn ReadSeek, range: &Range<u64>, out: &mut Vec<u8>) -> Result<()> {
    let len = range.end - range.start;
    reader.seek(SeekFrom::Start(range.start))?;
    if Read::take(&mut *reader, len).read_to_end(out)? as u64 != len {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
    }
    Ok(())
}

/// Transfer syntax and start of the data set. Files without a preamble or
/// without file meta information are accepted when they look like DICOM.
fn locate_data_set(reader: &mut dyn ReadSeek, len: u64) -> Result<(String, u64)> {
    let mut head = Vec::new();
    read_range(reader, &(0..len.min(132)), &mut head)?;
    let start = if head.get(128..132) == Some(b"DICM") {
        132
    } else if head.starts_with(b"DICM") {
        4
    } else if matches!(head.get(..4), Some([2 | 8, 0, _, 0])) {
        0
    } else {
        return Err(DicomError::NotDicom);
    };
    let (uid, data) = Walker::new(reader, start, len)?.file_meta()?;
    if let Some(uid) = uid.filter(|u| !u.is_empty()) {
        return Ok((uid, data));
    }
    // Without a transfer syntax only uncompressed little endian is likely.
    let mut first = Vec::new();
    read_range(reader, &(data..len.min(data + 6)), &mut first)?;
    let explicit = first.len() == 6 && first[4..].iter().all(u8::is_ascii_uppercase);
    let uid = if explicit {
        "1.2.840.10008.1.2.1"
    } else {
        "1.2.840.10008.1.2"
    };
    Ok((uid.to_owned(), data))
}

fn metadata(obj: &Obj, transfer_syntax_uid: String, image: Option<ImageInfo>) -> Metadata {
    let get = |a| attrs::text(obj, a);
    let integer = |a| attrs::text(obj, a).and_then(|s| s.parse().ok());
    let said = get(attrs::LOSSY).is_some_and(|v| v.trim() == "01");
    Metadata {
        laterality: laterality(obj),
        projection: projection(obj),
        lossy: said || crate::codec::is_lossy(&transfer_syntax_uid),
        lossy_ratio: attrs::number(obj, attrs::LOSSY_RATIO).ok().flatten(),
        transfer_syntax_uid,
        sop_class_uid: get(attrs::SOP_CLASS_UID),
        sop_instance_uid: get(attrs::SOP_INSTANCE_UID),
        study_instance_uid: get(attrs::STUDY_INSTANCE_UID),
        series_instance_uid: get(attrs::SERIES_INSTANCE_UID),
        frame_of_reference_uid: get(attrs::FRAME_OF_REFERENCE_UID),
        modality: get(attrs::MODALITY),
        patient_name: get(attrs::PATIENT_NAME),
        patient_id: get(attrs::PATIENT_ID),
        patient_birth_date: get(attrs::PATIENT_BIRTH_DATE),
        patient_sex: get(attrs::PATIENT_SEX),
        accession_number: get(attrs::ACCESSION_NUMBER),
        study_date: get(attrs::STUDY_DATE),
        study_time: get(attrs::STUDY_TIME),
        study_description: get(attrs::STUDY_DESCRIPTION),
        series_description: get(attrs::SERIES_DESCRIPTION),
        series_number: integer(attrs::SERIES_NUMBER),
        instance_number: integer(attrs::INSTANCE_NUMBER),
        units: get(attrs::UNITS),
        magnification: attrs::number(obj, attrs::MAGNIFICATION).ok().flatten(),
        has_modality_lut: !items(obj, attrs::MODALITY_LUT).is_empty(),
        image,
    }
}

fn laterality(obj: &Obj) -> Option<char> {
    [attrs::IMAGE_LATERALITY, attrs::LATERALITY]
        .into_iter()
        .filter_map(|a| attrs::text(obj, a))
        .find_map(|text| match text.trim() {
            "L" => Some('L'),
            "R" => Some('R'),
            "B" => Some('B'),
            _ => None,
        })
}

/// View Position, or the code of the view. Mammograms have the code for certain, and the short
/// words are those that are used for them everywhere (PS3.16 CID 4014).
fn projection(obj: &Obj) -> Option<String> {
    let said = |obj: &Obj, a| {
        let text = attrs::text(obj, a)?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    };
    if let Some(position) = said(obj, attrs::VIEW_POSITION) {
        return Some(position);
    }
    let code = items(obj, attrs::VIEW_CODES).first()?;
    let short = match said(code, attrs::CODE_VALUE).as_deref() {
        Some("R-10242" | "399162004") => "CC",
        Some("R-10226" | "399368009") => "MLO",
        Some("R-10224" | "399260004") => "ML",
        Some("R-10228" | "399352003") => "LM",
        Some("R-10230" | "399099002") => "LMO",
        _ => return said(code, attrs::CODE_MEANING),
    };
    Some(short.to_owned())
}
