use std::borrow::Cow;
use std::fmt;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

use dicom_core::{Tag, VR};
use dicom_dictionary_std::tags;

use crate::clean::{Cleaner, blank_document, patient_key, put};
use crate::data::{self, Element, PIXEL_DATA, Reader, Syntax, Value, find, trim};
use crate::error::{Error, Result};
use crate::known::{self, Known};
use crate::mapping::{Mapping, NewPatient, new_uid};
use crate::profile::{Dates, Profile};
use crate::table::EDITION;

const DICOMDIR: &str = "1.2.840.10008.1.3.10";
/// Names this software. From a random UUID.
const IMPLEMENTATION_CLASS_UID: &str = "2.25.110729101783829039241072085819385633481";
const IMPLEMENTATION_VERSION: &str = concat!("VIEWER_DEID_", env!("CARGO_PKG_VERSION_PATCH"));

/// Why a person should look at the copy before it is given away.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Warning {
    /// Burned In Annotation is YES.
    BurnedInAnnotation,
    /// Secondary captures and screenshots often show the patient's name.
    SecondaryCapture,
    /// Ultrasound images often show the patient's name.
    Ultrasound,
    /// The document was replaced by a blank one; its other attributes remain.
    EncapsulatedDocument,
    /// The content of the report was replaced by a dummy item.
    StructuredReport,
    /// Recognizable Visual Features is YES: the face can be rebuilt.
    RecognizableVisualFeatures,
    /// Overlays were kept, as the profile asks. They can show names.
    OverlaysKept,
    /// An overlay is stored in unused bits of the pixel data and is still
    /// there.
    OverlayInPixelData,
    /// The compressed pixel data has comment or application segments, which
    /// can hold any text.
    TextInPixelData,
    /// The object is a video, which was copied as it is.
    Video,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BurnedInAnnotation => "the file says that text is burnt into the image",
            Self::SecondaryCapture => "screen captures often show patient data in the image",
            Self::Ultrasound => "ultrasound images often show patient data in the image",
            Self::EncapsulatedDocument => "the document was replaced by a blank one",
            Self::StructuredReport => "the content of the report was removed",
            Self::RecognizableVisualFeatures => "the file says that the face can be recognised",
            Self::OverlaysKept => "overlays were kept and can show patient data",
            Self::OverlayInPixelData => "an overlay is still inside the pixel data",
            Self::TextInPixelData => "the compressed image has embedded comments",
            Self::Video => {
                "a name in the pictures, the sound or the text inside a video is not removed and \
                 cannot be found; play all of it"
            }
        })
    }
}

/// What was written.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Report {
    pub warnings: Vec<Warning>,
    pub sop_class_uid: String,
    /// SOP Instance UID of the copy.
    pub sop_instance_uid: String,
    pub transfer_syntax_uid: String,
}

/// Replaces identifiers in the same way over many files.
///
/// Each session makes its own random UIDs, pseudonyms and date offsets.
/// Copies from two sessions cannot be linked, unless the mapping was saved.
pub struct Session {
    pub(crate) profile: Profile,
    pub(crate) mapping: Mapping,
}

/// Leaves out the mapping, which holds patient data.
impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub fn new(profile: Profile) -> Self {
        Self {
            profile,
            mapping: Mapping::default(),
        }
    }

    /// Continue with a mapping written by [`Self::save_mapping`], so that
    /// later copies match earlier ones.
    pub fn with_mapping(profile: Profile, path: &Path) -> Result<Self> {
        let text = std::fs::read(path).map_err(Error::io("read the mapping"))?;
        let text = String::from_utf8(text).map_err(|_| Error::Mapping { line: 1 })?;
        Ok(Self {
            profile,
            mapping: Mapping::from_text(&text)?,
        })
    }

    /// Write which original UIDs and patients the copies stand for.
    ///
    /// **This file is identifying data.** It undoes the de-identification, so
    /// it must be protected like the originals and never be given away with
    /// the copies. Nothing is saved unless this is called. The file must not
    /// exist yet. On Unix only the owner can read it; on Windows it gets the
    /// permissions of its folder.
    pub fn save_mapping(&self, path: &Path) -> Result<()> {
        write_new(path, true, &|out| {
            out.write_all(self.mapping.to_text().as_bytes())
                .map_err(Error::io("write the mapping"))
        })
    }

    /// Write a de-identified copy of `source` to `target`, which must not
    /// exist yet. After an error there is no target file.
    pub fn deidentify_file(&mut self, source: &Path, target: &Path) -> Result<Report> {
        self.deidentify_file_as(source, target, None)
    }

    /// The same, and the copy calls the patient as the user wants. Refused when that repeats
    /// a name, number or birth date that identifies somebody in the source.
    pub fn deidentify_file_as(
        &mut self,
        source: &Path,
        target: &Path,
        new: Option<&NewPatient>,
    ) -> Result<Report> {
        if target.symlink_metadata().is_ok() {
            return Err(Error::TargetExists);
        }
        let bytes = read_file(source)?;
        let mut inflated = Vec::new();
        let copy = self.copy(&bytes, &mut inflated, new)?;
        write_new(target, false, &|out| copy.write(out))?;
        Ok(copy.report)
    }

    /// As [`Self::deidentify_file`], in memory.
    pub fn deidentify_bytes(&mut self, source: &[u8]) -> Result<(Vec<u8>, Report)> {
        let mut inflated = Vec::new();
        let copy = self.copy(source, &mut inflated, None)?;
        let mut out = Vec::new();
        copy.write(&mut out)?;
        Ok((out, copy.report))
    }

    fn copy<'a>(
        &mut self,
        bytes: &'a [u8],
        inflated: &'a mut Vec<u8>,
        new: Option<&NewPatient>,
    ) -> Result<Copy<'a>> {
        let source = Source::read(bytes, inflated)?;
        let set = source.set;
        if let Some(new) = new {
            self.check_new(new, &source.known, &set)?;
            self.mapping.choose(patient_key(&set), new)?;
        }
        let text = |set: &[Element], tag| find(set, tag).map_or(String::new(), uid_text);
        let or_meta = |value: String, tag| match value.is_empty() {
            true => text(&source.meta, tag),
            false => value,
        };
        let class = text(&set, tags::SOP_CLASS_UID);
        let class = or_meta(class, tags::MEDIA_STORAGE_SOP_CLASS_UID);
        if class.is_empty() {
            return Err(Error::MissingSopClass);
        }
        let mut warnings = self.inspect(&class, &set)?;
        if viewer_dicom_core::is_video(&source.transfer_syntax) {
            if !self.profile.allow_videos {
                return Err(Error::Video);
            }
            // This says all that the search for comments of an image can say.
            warnings.retain(|w| *w != Warning::TextInPixelData);
            warnings.push(Warning::Video);
        }
        // A mapped UID, unless the profile keeps UIDs.
        let meta_instance = find(&source.meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID)
            .map(|e| Element::text(tags::SOP_INSTANCE_UID, VR::UI, e.bytes()));

        let mut cleaner = Cleaner::new(&self.profile, &mut self.mapping, &source.known, &set)?;
        let mut set = cleaner.main(set)?;
        let mut instance = text(&set, tags::SOP_INSTANCE_UID);
        if instance.is_empty() {
            let from_meta = cleaner.main(meta_instance.into_iter().collect())?;
            instance = text(&from_meta, tags::SOP_INSTANCE_UID);
            if instance.is_empty() {
                instance = new_uid()?;
            }
            put(
                &mut set,
                Element::text(tags::SOP_INSTANCE_UID, VR::UI, &*instance),
            );
        }
        if find(&set, tags::SOP_CLASS_UID).is_none_or(Element::is_empty) {
            put(
                &mut set,
                Element::text(tags::SOP_CLASS_UID, VR::UI, &*class),
            );
        }
        if warnings.contains(&Warning::EncapsulatedDocument) {
            blank_document(&mut set);
            let length = find(&set, tags::ENCAPSULATED_DOCUMENT).map_or(0, |e| e.bytes().len());
            let length = match source.syntax {
                Syntax::ExplicitBe => (length as u32).to_be_bytes(),
                _ => (length as u32).to_le_bytes(),
            };
            put(
                &mut set,
                Element::text(tags::ENCAPSULATED_DOCUMENT_LENGTH, VR::UL, length),
            );
        }
        let overlays = set
            .iter()
            .any(|e| matches!(e.tag, Tag(0x6000..=0x60FF, 0x3000)));
        if overlays {
            warnings.push(Warning::OverlaysKept);
        }
        self.state_method(&mut set, overlays);
        data::sort(&mut set);
        known::verify(
            &set,
            source.syntax,
            &source.known,
            &self.mapping,
            &self.profile,
            &|_, _| false,
        )?;
        Ok(Copy {
            set,
            syntax: source.syntax,
            deflated: source.deflated,
            report: Report {
                warnings,
                sop_class_uid: class,
                sop_instance_uid: instance,
                transfer_syntax_uid: source.transfer_syntax,
            },
        })
    }

    /// Also short ones, which are not looked for in other text.
    fn check_new(&self, new: &NewPatient, known: &Known, set: &[Element]) -> Result<()> {
        let old = [
            tags::PATIENT_ID,
            tags::PATIENT_NAME,
            tags::PATIENT_BIRTH_DATE,
        ];
        let old = old.map(|tag| find(set, tag).map_or(&[][..], |e| trim(e.bytes())));
        for text in [new.name(), new.id()] {
            let bytes = text.as_bytes();
            let same = old
                .iter()
                .any(|o| !o.is_empty() && o.eq_ignore_ascii_case(bytes));
            if same || known.is_in_text(bytes, 0) {
                return Err(Error::NewNameTells);
            }
        }
        Ok(())
    }

    /// Refuse what the profile does not allow and collect the warnings.
    fn inspect(&self, class: &str, set: &[Element]) -> Result<Vec<Warning>> {
        let text = |tag| {
            let bytes = find(set, tag).map_or(&[][..], |e| trim(e.bytes()));
            String::from_utf8_lossy(bytes)
        };
        let has = |tag| find(set, tag).is_some();
        let storage = class
            .strip_prefix("1.2.840.10008.5.1.4.1.1.")
            .unwrap_or_default();
        let family = |f: &str| {
            let rest = storage.strip_prefix(f);
            rest.is_some_and(|r| r.is_empty() || r.starts_with('.'))
        };
        if class == DICOMDIR || has(tags::DIRECTORY_RECORD_SEQUENCE) {
            return Err(Error::Dicomdir);
        }
        let modality = text(tags::MODALITY);
        let mut out = Vec::new();
        if family("88") || has(tags::CONTENT_SEQUENCE) || matches!(&*modality, "SR" | "KO") {
            if !self.profile.allow_structured_reports {
                return Err(Error::StructuredReport);
            }
            out.push(Warning::StructuredReport);
        }
        if family("104") || has(tags::ENCAPSULATED_DOCUMENT) || modality == "DOC" {
            if !self.profile.allow_encapsulated_documents {
                return Err(Error::EncapsulatedDocument);
            }
            out.push(Warning::EncapsulatedDocument);
        }
        if text(tags::BURNED_IN_ANNOTATION).eq_ignore_ascii_case("YES") {
            out.push(Warning::BurnedInAnnotation);
        }
        if text(tags::RECOGNIZABLE_VISUAL_FEATURES).eq_ignore_ascii_case("YES") {
            out.push(Warning::RecognizableVisualFeatures);
        }
        if family("7") || has(tags::CONVERSION_TYPE) || text(tags::IMAGE_TYPE).contains("SCREEN") {
            out.push(Warning::SecondaryCapture);
        }
        // 3 and 6 are ultrasound, 6.1, 6.2 and 3.1 too.
        if family("3") || family("6") || matches!(&*modality, "US" | "IVUS") {
            out.push(Warning::Ultrasound);
        }
        let embedded = set.iter().any(|e| {
            matches!(e.tag, Tag(0x6000..=0x60FF, 0x0102))
                && e.bytes().iter().any(|b| *b != 0)
                && !has(Tag(e.tag.0, 0x3000))
        });
        if embedded {
            out.push(Warning::OverlayInPixelData);
        }
        if let Some(Value::Fragments(bytes)) = find(set, PIXEL_DATA).map(|e| &e.value)
            && has_comments(bytes)
        {
            out.push(Warning::TextInPixelData);
        }
        Ok(out)
    }

    /// The attributes that say that and how the copy was de-identified.
    pub(crate) fn state_method(&self, set: &mut Vec<Element>, overlays: bool) {
        let p = &self.profile;
        let mut codes = vec![("113100", "Basic Application Confidentiality Profile")];
        if p.clean_descriptors {
            codes.push(("113105", "Clean Descriptors Option"));
        }
        let temporal = match p.dates {
            Dates::Remove => "REMOVED",
            Dates::Shift => {
                codes.push((
                    "113107",
                    "Retain Longitudinal Temporal Information Modified Dates Option",
                ));
                "MODIFIED"
            }
            Dates::Keep => {
                codes.push((
                    "113106",
                    "Retain Longitudinal Temporal Information Full Dates Option",
                ));
                "UNMODIFIED"
            }
        };
        if p.retain_patient_characteristics {
            codes.push(("113108", "Retain Patient Characteristics Option"));
        }
        if p.retain_device_identity {
            codes.push(("113109", "Retain Device Identity Option"));
        }
        if p.retain_uids {
            codes.push(("113110", "Retain UIDs Option"));
        }
        let mut method = vec![
            concat!("viewer-deid ", env!("CARGO_PKG_VERSION")).to_owned(),
            format!("DICOM PS3.15 {EDITION} Annex E"),
        ];
        if overlays {
            // The profile demands that overlays go, so it is not claimed.
            method.push("Not conformant: overlays kept".to_owned());
        } else {
            let items = codes
                .iter()
                .map(|(code, meaning)| {
                    vec![
                        Element::text(tags::CODE_VALUE, VR::SH, *code),
                        Element::text(tags::CODING_SCHEME_DESIGNATOR, VR::SH, "DCM"),
                        Element::text(tags::CODE_MEANING, VR::LO, *meaning),
                    ]
                })
                .collect();
            put(
                set,
                Element {
                    tag: tags::DEIDENTIFICATION_METHOD_CODE_SEQUENCE,
                    vr: VR::SQ,
                    value: Value::Items(items),
                },
            );
        }
        for (tag, vr, text) in [
            (tags::PATIENT_IDENTITY_REMOVED, VR::CS, "YES"),
            (
                tags::DEIDENTIFICATION_METHOD,
                VR::LO,
                method.join("\\").as_str(),
            ),
            (
                tags::LONGITUDINAL_TEMPORAL_INFORMATION_MODIFIED,
                VR::CS,
                temporal,
            ),
        ] {
            put(set, Element::text(tag, vr, text));
        }
    }
}

pub(crate) fn uid_text(e: &Element) -> String {
    let bytes = trim(e.bytes());
    let valid = bytes.len() <= 64 && bytes.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    match valid {
        true => String::from_utf8_lossy(bytes).into_owned(),
        false => String::new(),
    }
}

/// A parsed source file.
pub(crate) struct Source<'a> {
    meta: Vec<Element<'a>>,
    pub transfer_syntax: String,
    pub syntax: Syntax,
    pub deflated: bool,
    pub set: Vec<Element<'a>>,
    pub known: Known,
}

impl<'a> Source<'a> {
    /// Files without a preamble or without file meta information are accepted
    /// when they look like DICOM.
    pub fn read(bytes: &'a [u8], inflated: &'a mut Vec<u8>) -> Result<Self> {
        let start = if bytes.get(128..132) == Some(b"DICM") {
            132
        } else if bytes.starts_with(b"DICM") {
            4
        } else if matches!(bytes, [2 | 8, 0, _, 0, ..]) {
            0
        } else {
            return Err(Error::NotDicom);
        };
        let (meta, start) = Reader::new(bytes, start)?.file_meta()?;
        let mut uid = find(&meta, tags::TRANSFER_SYNTAX_UID).map_or(String::new(), uid_text);
        if uid.is_empty() {
            // Without a transfer syntax only uncompressed little endian is
            // likely.
            let vr = bytes.get(start + 4..start + 6).unwrap_or_default();
            uid = match vr.len() == 2 && vr.iter().all(u8::is_ascii_uppercase) {
                true => "1.2.840.10008.1.2.1".to_owned(),
                false => "1.2.840.10008.1.2".to_owned(),
            };
        }
        let syntax = match uid.as_str() {
            // Private to GE: big-endian pixels only.
            "1.2.840.113619.5.2" => Syntax::ImplicitLe,
            uid => Syntax::of(uid),
        };
        // The second one is JPIP Referenced Deflate.
        let deflated = matches!(
            uid.as_str(),
            "1.2.840.10008.1.2.1.99" | "1.2.840.10008.1.2.4.95"
        );
        let reader = if deflated {
            *inflated = viewer_dicom_core::bounded::inflate(&bytes[start..])?;
            Reader::new(inflated, 0)?
        } else {
            Reader::new(bytes, start)?
        };
        let mut set = reader.data_set(syntax)?;
        // Before repeated elements go.
        let known = Known::of(&set);
        data::sort(&mut set);
        Ok(Self {
            meta,
            transfer_syntax: uid,
            syntax,
            deflated,
            set,
            known,
        })
    }
}

/// A copy that is ready to be written.
pub(crate) struct Copy<'a> {
    pub set: Vec<Element<'a>>,
    pub syntax: Syntax,
    pub deflated: bool,
    pub report: Report,
}

impl Copy<'_> {
    pub fn write(&self, out: &mut dyn Write) -> Result<()> {
        self.write_io(out).map_err(Error::io("write the copy"))
    }

    fn write_io(&self, out: &mut dyn Write) -> std::io::Result<()> {
        let report = &self.report;
        let meta = [
            Element {
                tag: tags::FILE_META_INFORMATION_VERSION,
                vr: VR::OB,
                value: Value::Bytes(Cow::Borrowed(&[0, 1])),
            },
            Element::text(
                tags::MEDIA_STORAGE_SOP_CLASS_UID,
                VR::UI,
                &*report.sop_class_uid,
            ),
            Element::text(
                tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
                VR::UI,
                &*report.sop_instance_uid,
            ),
            Element::text(
                tags::TRANSFER_SYNTAX_UID,
                VR::UI,
                &*report.transfer_syntax_uid,
            ),
            Element::text(
                tags::IMPLEMENTATION_CLASS_UID,
                VR::UI,
                IMPLEMENTATION_CLASS_UID,
            ),
            Element::text(
                tags::IMPLEMENTATION_VERSION_NAME,
                VR::SH,
                IMPLEMENTATION_VERSION,
            ),
        ];
        let mut group = Vec::new();
        data::write_set(&mut group, &meta, Syntax::ExplicitLe)?;
        let length = Element::text(
            tags::FILE_META_INFORMATION_GROUP_LENGTH,
            VR::UL,
            (group.len() as u32).to_le_bytes(),
        );
        out.write_all(&[0; 128])?;
        out.write_all(b"DICM")?;
        data::write_set(out, &[length], Syntax::ExplicitLe)?;
        out.write_all(&group)?;
        if !self.deflated {
            return data::write_set(out, &self.set, self.syntax);
        }
        let mut encoder = flate2::write::DeflateEncoder::new(out, flate2::Compression::default());
        data::write_set(&mut encoder, &self.set, self.syntax)?;
        encoder.try_finish()?;
        let odd = encoder.total_out() % 2 == 1;
        let out = encoder.finish()?;
        out.write_all(&[0][..usize::from(odd)])
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let failed = Error::io("read the source");
    let mut file = std::fs::File::open(path).map_err(&failed)?;
    let len = file.metadata().map_err(&failed)?.len();
    let mut bytes = Vec::new();
    let len = usize::try_from(len).map_err(|_| Error::TooLarge)?;
    bytes.try_reserve_exact(len).map_err(|_| Error::TooLarge)?;
    file.read_to_end(&mut bytes).map_err(&failed)?;
    Ok(bytes)
}

type Fill<'a> = &'a dyn Fn(&mut dyn Write) -> Result<()>;

/// Write a file that appears only when it is complete. The temporary file is
/// next to it, has a name that says nothing, and is deleted on errors.
fn write_new(target: &Path, private: bool, fill: Fill) -> Result<()> {
    if target.symlink_metadata().is_ok() {
        return Err(Error::TargetExists);
    }
    let folder = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(".deid-").suffix(".tmp");
    #[cfg(unix)]
    if !private {
        // Temporary files are private; a copy gets the usual permissions.
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut file = builder
        .tempfile_in(folder)
        .map_err(Error::io("create the target"))?;
    let mut out = BufWriter::with_capacity(1 << 16, file.as_file_mut());
    fill(&mut out)?;
    out.flush().map_err(Error::io("write the target"))?;
    drop(out);
    file.as_file()
        .sync_all()
        .map_err(Error::io("write the target"))?;
    file.persist(target)
        .map(drop)
        .map_err(|e| Error::io("rename the target")(e.error))
}

/// Looks in the headers of JPEG, JPEG-LS and JPEG 2000 streams for segments
/// that can hold text.
fn has_comments(mut fragments: &[u8]) -> bool {
    while let Some((head, rest)) = fragments.split_first_chunk::<8>() {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some((fragment, next)) = rest.split_at_checked(len) else {
            return false;
        };
        if stream_has_comments(fragment) {
            return true;
        }
        fragments = next;
    }
    false
}

fn stream_has_comments(stream: &[u8]) -> bool {
    let jpeg2000 = stream.starts_with(&[0xFF, 0x4F]);
    if !jpeg2000 && !stream.starts_with(&[0xFF, 0xD8]) {
        return false;
    }
    let mut at = 2;
    while let Some([0xFF, marker, a, b]) = stream.get(at..at + 4) {
        let len = usize::from(u16::from_be_bytes([*a, *b]));
        match (jpeg2000, marker) {
            (true, 0x64) | (false, 0xFE) => return true,
            // JFIF, SPIFF and Adobe segments hold numbers.
            (false, 0xE0 | 0xE8 | 0xEE) => {}
            (false, 0xE1..=0xEF) => return true,
            // The first tile or scan ends the header.
            (true, 0x90) | (false, 0xDA) => return false,
            _ => {}
        }
        at += 2 + len;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A writer that is full after some bytes.
    struct Full<'a>(&'a mut dyn Write, usize);

    impl Write for Full<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.1 == 0 {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            let n = self.0.write(&buf[..buf.len().min(self.1)])?;
            self.1 -= n;
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    #[test]
    fn full_disk_leaves_no_file() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("copy.dcm");
        for limit in [0, 100, 200_000] {
            let failed = write_new(&target, false, &|out| {
                // What reached the disk before the error must go too.
                Full(out, limit)
                    .write_all(&vec![7; 300_000])
                    .map_err(Error::io("write the copy"))
            });
            assert!(matches!(
                failed,
                Err(Error::Io {
                    kind: std::io::ErrorKind::StorageFull,
                    ..
                })
            ));
            assert_eq!(folder.path().read_dir().unwrap().count(), 0);
        }
    }

    #[test]
    fn finds_comments_in_compressed_streams() {
        let item = |s: &[u8]| {
            let mut out = vec![0xFE, 0xFF, 0x00, 0xE0];
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s);
            out
        };
        let table = item(&[]);
        let plain = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 1, 0xFF, 0xDA, 0, 2];
        let comment = [
            0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 1, 1, 0xFF, 0xFE, 0, 4, b'D', b'r',
        ];
        let j2k = [0xFF, 0x4F, 0xFF, 0x51, 0, 2, 0xFF, 0x64, 0, 3, b'x'];
        assert!(!has_comments(&[table.clone(), item(&plain)].concat()));
        assert!(has_comments(
            &[table.clone(), item(&plain), item(&comment)].concat()
        ));
        assert!(has_comments(&[table, item(&j2k)].concat()));
        // Damaged streams must not loop or panic.
        assert!(!has_comments(&item(&[
            0xFF, 0xD8, 0xFF, 0xDB, 0, 0, 0xFF, 0xDB, 0, 0
        ])));
        assert!(!has_comments(&[0xFE, 0xFF, 0x00, 0xE0, 255, 255, 255, 255]));
    }
}
