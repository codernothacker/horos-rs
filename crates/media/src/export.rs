//! Writes a file set: a folder, an ISO image or a zip file.
//!
//! Everything is made in a new folder beside the target and gets its name at
//! the very end. So a target is complete or not there, and to undo a run is to
//! remove that one folder.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dicom_core::Tag;
use dicom_core::dictionary::{DataDictionary, DataDictionaryEntry};
use dicom_dictionary_std::{StandardDataDictionary, tags};
use dicom_encoding::TransferSyntaxIndex;
use dicom_transfer_syntax_registry::TransferSyntaxRegistry;
use sha2::{Digest, Sha256};
use viewer_deid::{Session, Warning};
use viewer_dicom_core::DicomFile;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, ZipArchive, ZipWriter};

use crate::convert;
use crate::dicomdir::{Builder, FILE_SET_ID, file_id};
use crate::disk::{self, Disk, Hash, RealDisk, pump};
use crate::error::{Error, Reasons, Result};
use crate::iso::{self, Plan};
use crate::record::{self, Change};
use crate::wire;

/// Space that a file or folder takes besides its content, at most.
const CLUSTER: u64 = 4096;

/// Which transfer syntaxes the files may have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaProfile {
    /// Any. Nothing is decompressed, and [`Report::beyond_profiles`] counts
    /// what no General Purpose profile allows.
    #[default]
    KeepAll,
    /// STD-GEN-CD: Explicit VR Little Endian only. Every reader of discs can
    /// use it.
    GeneralPurposeCd,
    /// STD-GEN-DVD-JPEG and its relatives for USB and BD: also JPEG Baseline,
    /// Extended and Lossless (first-order prediction).
    GeneralPurposeJpeg,
    /// STD-GEN-DVD-J2K and its relatives: also JPEG 2000.
    GeneralPurposeJpeg2000,
}

impl MediaProfile {
    pub fn allows(self, transfer_syntax: &str) -> bool {
        let extra: &[&str] = match self {
            Self::KeepAll => return true,
            Self::GeneralPurposeCd => &[],
            Self::GeneralPurposeJpeg => &[
                "1.2.840.10008.1.2.4.50",
                "1.2.840.10008.1.2.4.51",
                "1.2.840.10008.1.2.4.70",
            ],
            Self::GeneralPurposeJpeg2000 => &["1.2.840.10008.1.2.4.90", "1.2.840.10008.1.2.4.91"],
        };
        transfer_syntax == wire::EXPLICIT_LE || extra.contains(&transfer_syntax)
    }
}

/// What happens to a file whose transfer syntax the profile does not allow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Forbidden {
    /// Write it as Explicit VR Little Endian without compression, and leave it
    /// out if that is not possible.
    #[default]
    Convert,
    LeaveOut,
}

#[derive(Clone, Default)]
pub enum Container {
    #[default]
    Folder,
    /// An ISO 9660 image. Windows can burn and mount it.
    Iso,
    /// With a password the content is encrypted with AES-256 (WinZip AE-2).
    /// Windows Explorer may not open that; 7-Zip does. The names in it, which
    /// say nothing, stay readable. There is no other kind of password.
    Zip { password: Option<String> },
}

/// Leaves out the password.
impl fmt::Debug for Container {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Folder => "Folder",
            Self::Iso => "Iso",
            Self::Zip { password: None } => "Zip",
            Self::Zip { password: Some(_) } => "Zip with a password",
        })
    }
}

/// What to export, and to where.
#[derive(Clone, Default)]
pub struct Request {
    /// Files, not folders. They are only read.
    pub sources: Vec<PathBuf>,
    /// The new folder or file. It must not exist, but the folder that it goes
    /// into must. The only name that this crate does not choose.
    pub target: PathBuf,
    pub container: Container,
    pub profile: MediaProfile,
    pub forbidden: Forbidden,
    /// Bytes to allow for the files that [`export_and_add`] is given.
    pub added: u64,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("sources", &self.sources.len())
            .field("container", &self.container)
            .field("profile", &self.profile)
            .field("forbidden", &self.forbidden)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Looking at the sources and the free space.
    Preparing,
    /// Writing the files and reading each one back.
    Copying,
    /// Writing the ISO image or the zip file.
    Packing,
    /// Reading that back.
    Checking,
}

/// How far a stage is. The numbers are bytes, but files while preparing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u64,
    /// An estimate while copying.
    pub total: u64,
}

/// Why a source is not in the export.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LeftOut {
    #[error("the file could not be read: {0}")]
    Io(io::ErrorKind),
    #[error("the file changed while it was read")]
    Changed,
    #[error("the file is not DICOM, or it is damaged")]
    NotReadable,
    #[error("a DICOMDIR is not copied; the export has its own")]
    Dicomdir,
    #[error("the file has no SOP Class UID or SOP Instance UID")]
    NoIdentity,
    #[error("a DICOMDIR has no place for this kind of object below a series")]
    NoRecordType,
    /// Nothing is lost.
    #[error("the same file is in the export already")]
    Duplicate,
    /// The content differs, and a file set can hold only one of them.
    #[error("another file with the same SOP Instance UID is in the export")]
    Conflict,
    #[error("the media profile does not allow the transfer syntax")]
    TransferSyntax,
    #[error("the file cannot be converted for the media profile")]
    NotConvertible,
    #[error(
        "a video cannot be written without compression, and the media profile does not allow \
         videos; choose to keep the files as they are"
    )]
    Video,
    /// The reason of `viewer_deid`, without patient data.
    #[error("the file could not be de-identified: {0}")]
    Deidentify(String),
}

/// What the result is not as it was in the sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Note {
    /// A value in the DICOMDIR. The file itself was not changed.
    Value(Tag, Change),
    /// Written as Explicit VR Little Endian without compression.
    Converted,
    /// The file got a new preamble and file meta group, because its own were
    /// missing, incomplete or not those of the object.
    NewHeader,
    /// From the de-identification: a person should look at the file.
    Warning(Warning),
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(tag, Change::Replaced) => {
                let name = tag_name(*tag);
                write!(
                    f,
                    "{name} has no valid value; the DICOMDIR has a made-up one"
                )
            }
            Self::Value(tag, _) => {
                write!(
                    f,
                    "{} was shortened or cleaned for the DICOMDIR",
                    tag_name(*tag)
                )
            }
            Self::Converted => f.write_str("the image was written without compression"),
            Self::NewHeader => {
                f.write_str("the header of the file was missing or wrong; it has a new one")
            }
            Self::Warning(warning) => warning.fmt(f),
        }
    }
}

/// `Patient ID` for (0010,0020).
fn tag_name(tag: Tag) -> String {
    let Some(entry) = StandardDataDictionary.by_tag(tag) else {
        return format!("({:04X},{:04X})", tag.0, tag.1);
    };
    let letters: Vec<char> = entry.alias().chars().collect();
    let mut name = String::new();
    for (i, c) in letters.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| letters[i].is_lowercase());
        let after = letters.get(i + 1).is_some_and(|c| c.is_lowercase());
        if c.is_uppercase() && (before == Some(true) || (before.is_some() && after)) {
            name.push(' ');
        }
        name.push(*c);
    }
    name
}

/// What people call a transfer syntax, or its UID when it is not known.
pub fn syntax_name(uid: &str) -> String {
    match TransferSyntaxRegistry.get(uid) {
        Some(syntax) => syntax.name().to_owned(),
        None => uid.to_owned(),
    }
}

/// What was written. Paths are those of the sources.
#[derive(Clone, Default)]
#[non_exhaustive]
pub struct Report {
    pub files: u64,
    pub patients: u64,
    pub studies: u64,
    pub series: u64,
    /// Size of the DICOM files.
    pub bytes: u64,
    pub left_out: Vec<(PathBuf, LeftOut)>,
    pub notes: Vec<(PathBuf, Note)>,
    /// Files in transfer syntaxes that no General Purpose profile allows, by
    /// UID. Another reader may not open them.
    pub beyond_profiles: BTreeMap<String, u64>,
}

/// Leaves out the paths, because they may name patients.
impl fmt::Debug for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let left_out: Vec<_> = self.left_out.iter().map(|(_, r)| r).collect();
        let notes: Vec<_> = self.notes.iter().map(|(_, n)| n).collect();
        f.debug_struct("Report")
            .field("files", &self.files)
            .field("patients", &self.patients)
            .field("studies", &self.studies)
            .field("series", &self.series)
            .field("bytes", &self.bytes)
            .field("left_out", &left_out)
            .field("notes", &notes)
            .field("beyond_profiles", &self.beyond_profiles)
            .finish()
    }
}

/// Called often. [`ControlFlow::Break`] cancels, and then nothing is left of
/// the export.
pub type OnProgress<'a> = dyn FnMut(Progress) -> ControlFlow<()> + 'a;

/// Room for an export, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Room {
    /// Size of the files as they are now.
    pub sources: u64,
    /// The most that the export takes while it is made. An ISO image or a zip
    /// file needs its content twice until it is finished.
    pub needed: u64,
    pub free: u64,
}

impl Room {
    fn check(self) -> Result<()> {
        if self.free < self.needed {
            return Err(Error::DiskFull {
                needed: self.needed,
                available: self.free,
            });
        }
        Ok(())
    }
}

/// Find out before an export whether it fits. [`export`] looks again.
pub fn space(request: &Request, progress: &mut OnProgress) -> Result<Room> {
    room(&RealDisk, request, &folder_of(&request.target)?, progress)
}

/// The folder that the target goes into. In Windows this form also allows for
/// paths of more than 260 characters.
fn folder_of(target: &Path) -> Result<PathBuf> {
    let parent = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    parent.canonicalize().map_err(|_| Error::BadTarget)
}

fn room(
    disk: &dyn Disk,
    request: &Request,
    folder: &Path,
    progress: &mut OnProgress,
) -> Result<Room> {
    let total = request.sources.len() as u64;
    let converts =
        request.profile != MediaProfile::KeepAll && request.forbidden == Forbidden::Convert;
    let (mut sources, mut needed) = (0, 64 * CLUSTER);
    for (i, path) in request.sources.iter().enumerate() {
        let now = Progress {
            stage: Stage::Preparing,
            done: i as u64,
            total,
        };
        if progress(now).is_break() {
            return Err(Error::Cancelled);
        }
        let mut size = path.metadata().map_or(0, |m| m.len());
        if converts
            && let Ok(file) = DicomFile::open(path)
            && convert::is_compressed(&file.metadata().transfer_syntax_uid)
            && !viewer_dicom_core::is_video(&file.metadata().transfer_syntax_uid)
            && !request.profile.allows(&file.metadata().transfer_syntax_uid)
        {
            size = size.max(convert::pixel_bytes(&file).unwrap_or(0));
        }
        sources += size;
        // A record in the DICOMDIR, perhaps a folder, and rounding.
        needed += size + 3 * CLUSTER;
    }
    needed += request.added;
    if !matches!(request.container, Container::Folder) {
        needed += sources + request.added + total * CLUSTER;
    }
    let free = disk.available(folder);
    let free = free.map_err(Error::io("find out the free space"))?;
    Ok(Room {
        sources,
        needed,
        free,
    })
}

/// Write a file set with a DICOMDIR.
///
/// With a `session` every file is de-identified by `viewer_deid` first; its
/// profile decides what happens, for example that reports are left out. Pass
/// the same session for exports that belong together.
///
/// The files and folders in the export have numbers for names. A source that
/// cannot be exported is listed in [`Report::left_out`], and the others are
/// written. So the report has to be shown.
///
/// # Errors
///
/// After an error nothing is at the target.
pub fn export(
    request: &Request,
    session: Option<&mut Session>,
    progress: &mut OnProgress,
) -> Result<Report> {
    export_with(&RealDisk, request, session, None, progress)
}

/// A file that is made for the export.
#[derive(Clone)]
pub struct Added {
    /// Stands for it in the report.
    pub source: PathBuf,
    pub bytes: Vec<u8>,
}

/// Makes more files when all sources are done. It gets the session, and the sources that
/// have a copy.
pub type Add<'a> = dyn FnMut(&mut Session, &[&Path]) -> Vec<Added> + 'a;

/// As [`export`], de-identified, with files that somebody makes for the copies. Those are
/// written as they come, so they must say nothing about the patient.
pub fn export_and_add(
    request: &Request,
    session: &mut Session,
    add: &mut Add,
    progress: &mut OnProgress,
) -> Result<Report> {
    export_with(&RealDisk, request, Some(session), Some(add), progress)
}

pub(crate) fn export_with(
    disk: &dyn Disk,
    request: &Request,
    session: Option<&mut Session>,
    add: Option<&mut Add>,
    progress: &mut OnProgress,
) -> Result<Report> {
    if let Container::Zip {
        password: Some(password),
    } = &request.container
        && password.is_empty()
    {
        return Err(Error::EmptyPassword);
    }
    let name = request.target.file_name().ok_or(Error::BadTarget)?;
    let parent = folder_of(&request.target)?;
    let target = parent.join(name);
    if target.symlink_metadata().is_ok() {
        return Err(Error::TargetExists);
    }
    let room = room(disk, request, &parent, progress)?;
    room.check()?;
    let mut run = Run {
        disk,
        request,
        progress,
        session,
        buffer: Vec::new(),
        report: Report::default(),
        written: Vec::new(),
        seen: HashMap::new(),
        done: 0,
        total: room.sources,
    };
    let staging = tempfile::Builder::new()
        .prefix(".dicom-export-")
        .tempdir_in(&parent)
        .map_err(Error::io("write into the target folder"))?;
    let set = staging.path().join("set");
    make_folder(&set)?;
    run.write_set(&set, add)?;
    let made = match &request.container {
        Container::Folder => set,
        Container::Iso => run.write_iso(&set, &staging.path().join("image"))?,
        Container::Zip { password } => {
            let password = password.as_deref();
            run.write_zip(&set, &staging.path().join("image"), password)?
        }
    };
    let (done, total) = (run.done, run.total);
    let last = match &request.container {
        Container::Folder => Stage::Copying,
        _ => Stage::Checking,
    };
    run.go_on(last, done, total)?;
    disk::rename(&made, &target)?;
    // What remains is the set that was packed. The export is complete, so it
    // is no error if that cannot be removed.
    drop(staging);
    Ok(run.report)
}

fn make_folder(path: &Path) -> Result<()> {
    std::fs::create_dir(path).map_err(Error::io("make a folder"))
}

/// A file of the set.
struct Written {
    /// With `/` between the parts.
    name: String,
    size: u64,
    hash: Hash,
}

/// What a file of the set will hold: some bytes, and then the rest of a file.
struct Content<'a> {
    start: Vec<u8>,
    rest: Option<(&'a Path, u64)>,
}

impl Content<'_> {
    fn open(&self) -> io::Result<Box<dyn Read + '_>> {
        let start = Cursor::new(&self.start);
        let Some((path, from)) = &self.rest else {
            return Ok(Box::new(start));
        };
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(*from))?;
        Ok(Box::new(start.chain(file)))
    }
}

/// Ready to be written.
struct Prepared<'a> {
    content: Content<'a>,
    file: DicomFile,
    kind: &'static str,
    class: String,
    instance: String,
    syntax: String,
    notes: Vec<Note>,
}

/// Why a source did not make it: leave it out, or stop.
enum Failure {
    LeaveOut(LeftOut),
    Stop(Error),
}

impl From<LeftOut> for Failure {
    fn from(reason: LeftOut) -> Self {
        Self::LeaveOut(reason)
    }
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Stop(e)
    }
}

fn unreadable(e: io::Error) -> LeftOut {
    LeftOut::Io(e.kind())
}

struct Run<'a> {
    disk: &'a dyn Disk,
    request: &'a Request,
    progress: &'a mut OnProgress<'a>,
    session: Option<&'a mut Session>,
    buffer: Vec<u8>,
    report: Report,
    written: Vec<Written>,
    /// By SOP Instance UID.
    seen: HashMap<String, Hash>,
    done: u64,
    total: u64,
}

impl<'a> Run<'a> {
    fn go_on(&mut self, stage: Stage, done: u64, total: u64) -> Result<()> {
        let progress = Progress { stage, done, total };
        match (self.progress)(progress) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(()) => Err(Error::Cancelled),
        }
    }

    fn require(&self, folder: &Path, needed: u64) -> Result<()> {
        let free = self.disk.available(folder);
        let free = free.map_err(Error::io("find out the free space"))?;
        let sources = self.total;
        Room {
            sources,
            needed,
            free,
        }
        .check()
    }

    fn write_set(&mut self, set: &Path, add: Option<&mut Add>) -> Result<()> {
        let mut builder = Builder::default();
        let request = self.request;
        // An estimate, so it may not be reached or passed.
        for path in &request.sources {
            let before = self.done;
            let size = path.metadata().map_or(0, |m| m.len());
            self.write_or_leave(path, None, set, &mut builder)?;
            self.done = before + size;
        }
        if let (Some(add), Some(session)) = (add, &mut self.session) {
            let lost = |r: &LeftOut| !matches!(r, LeftOut::Duplicate);
            let lost = self.report.left_out.iter().filter(|(_, r)| lost(r));
            let lost: HashSet<&Path> = lost.map(|(p, _)| p.as_path()).collect();
            let sources = request.sources.iter().map(PathBuf::as_path);
            let copied: Vec<&Path> = sources.filter(|p| !lost.contains(p)).collect();
            for Added { source, bytes } in add(session, &copied) {
                self.write_or_leave(&source, Some(bytes), set, &mut builder)?;
            }
        }
        if self.report.files == 0 {
            let reasons = std::mem::take(&mut self.report.left_out);
            return Err(Error::NothingToExport(Reasons(reasons)));
        }
        let [patients, studies, series] = builder.counts();
        self.report.patients = patients;
        self.report.studies = studies;
        self.report.series = series;
        let bytes = builder.finish()?;
        self.write_bytes(set, "DICOMDIR", bytes)?;
        let text = read_me(&self.report);
        self.write_bytes(set, "README.TXT", text.into_bytes())
    }

    fn write_bytes(&mut self, set: &Path, name: &str, bytes: Vec<u8>) -> Result<()> {
        let content = Content {
            start: bytes,
            rest: None,
        };
        match self.write(set, name.to_owned(), &content, None) {
            Ok(()) => Ok(()),
            Err(Failure::Stop(e)) => Err(e),
            Err(Failure::LeaveOut(_)) => Err(Error::Damaged),
        }
    }

    /// Only what stops everything is an error.
    fn write_or_leave(
        &mut self,
        path: &Path,
        made: Option<Vec<u8>>,
        set: &Path,
        builder: &mut Builder,
    ) -> Result<()> {
        match self.write_one(path, made, set, builder) {
            Ok(()) => Ok(()),
            Err(Failure::LeaveOut(reason)) => {
                self.report.left_out.push((path.to_owned(), reason));
                Ok(())
            }
            Err(Failure::Stop(e)) => Err(e),
        }
    }

    /// With the content if it was `made`, else that of the file.
    fn write_one(
        &mut self,
        path: &Path,
        made: Option<Vec<u8>>,
        set: &Path,
        builder: &mut Builder,
    ) -> Result<(), Failure> {
        let (done, total) = (self.done, self.total);
        self.go_on(Stage::Copying, done, total)?;
        let before = match made {
            Some(_) => None,
            None => Some(path.metadata().map_err(unreadable)?),
        };
        if before.as_ref().is_some_and(|b| !b.is_file()) {
            return Err(LeftOut::NotReadable.into());
        }
        let ready = self.prepare(path, made)?;
        if let Some(hash) = self.seen.get(&ready.instance).copied() {
            let same = self.hash_of(&ready.content)? == hash;
            return Err(match same {
                true => LeftOut::Duplicate.into(),
                false => LeftOut::Conflict.into(),
            });
        }
        // First the file and then its record: a source that cannot be read to
        // the end must not leave one.
        let work = "WORK";
        let unchanged = || {
            let Some(before) = &before else {
                return Some(());
            };
            let after = path.metadata().ok()?;
            let same =
                after.len() == before.len() && after.modified().ok() == before.modified().ok();
            same.then_some(())
        };
        self.write(set, work.to_owned(), &ready.content, Some(&unchanged))?;
        let added = builder.add(
            &ready.file,
            ready.kind,
            &ready.class,
            &ready.instance,
            &ready.syntax,
        )?;
        let parts = file_id(added.place);
        let mut folder = set.to_owned();
        for part in &parts[..4] {
            folder.push(part);
            if !folder.is_dir() {
                make_folder(&folder)?;
            }
        }
        disk::rename(&set.join(work), &folder.join(&parts[4]))?;
        let written = self.written.last_mut().expect("just written");
        written.name = parts.join("/");
        self.report.files += 1;
        self.report.bytes += written.size;
        self.seen.insert(ready.instance, written.hash);
        let profiles = [
            MediaProfile::GeneralPurposeJpeg,
            MediaProfile::GeneralPurposeJpeg2000,
        ];
        if !profiles.iter().any(|p| p.allows(&ready.syntax)) {
            *self.report.beyond_profiles.entry(ready.syntax).or_default() += 1;
        }
        let values = added.changes.into_iter().map(|(t, c)| Note::Value(t, c));
        let notes = ready.notes.into_iter().chain(values);
        let notes = notes.map(|n| (path.to_owned(), n));
        self.report.notes.extend(notes);
        Ok(())
    }

    /// Read a source, and de-identify and convert it where that is asked for. What was made
    /// for the export is only converted.
    fn prepare<'p>(
        &mut self,
        path: &'p Path,
        made: Option<Vec<u8>>,
    ) -> Result<Prepared<'p>, Failure> {
        let mut notes = Vec::new();
        let mut bytes = made;
        if let (Some(session), None) = (&mut self.session, &bytes) {
            // DICOMDIRs and other files are told apart below when possible.
            let source = std::fs::read(path).map_err(unreadable)?;
            let (copy, report) = session.deidentify_bytes(&source).map_err(|e| match e {
                viewer_deid::Error::NotDicom => LeftOut::NotReadable,
                viewer_deid::Error::Dicomdir => LeftOut::Dicomdir,
                e => LeftOut::Deidentify(e.to_string()),
            })?;
            notes.extend(report.warnings.into_iter().map(Note::Warning));
            bytes = Some(copy);
        }
        let (file, head) = match &bytes {
            Some(bytes) => {
                let head = wire::head(Cursor::new(bytes), bytes.len() as u64);
                (DicomFile::from_bytes(bytes.as_slice()), head)
            }
            None => {
                let source = File::open(path).map_err(unreadable)?;
                let len = source.metadata().map_err(unreadable)?.len();
                (DicomFile::open(path), wire::head(source, len))
            }
        };
        let file = file.map_err(|_| LeftOut::NotReadable)?;
        let head = head.map_err(|_| LeftOut::NotReadable)?;
        let meta = file.metadata();
        let set = file.data_set();
        let is_directory = |uid: &Option<String>| uid.as_deref() == Some(wire::DICOMDIR_CLASS);
        if set.get(tags::DIRECTORY_RECORD_SEQUENCE).is_some() || is_directory(&head.class) {
            return Err(LeftOut::Dicomdir.into());
        }
        // Those of the object count, and the header may repair them.
        let uid = |own: &Option<String>, other: &Option<String>| {
            let own = own.as_deref().and_then(|s| wire::uid_text(s.as_bytes()));
            own.or_else(|| other.clone())
        };
        let class = uid(&meta.sop_class_uid, &head.class).ok_or(LeftOut::NoIdentity)?;
        let instance = uid(&meta.sop_instance_uid, &head.instance).ok_or(LeftOut::NoIdentity)?;
        let has_pixels = !matches!(
            file.image(),
            Err(viewer_dicom_core::DicomError::NoPixelData)
        );
        let kind = record::kind(&class, has_pixels).ok_or(LeftOut::NoRecordType)?;

        let mut syntax = meta.transfer_syntax_uid.clone();
        let data_set = if self.request.profile.allows(&syntax) {
            None
        } else if self.request.forbidden == Forbidden::LeaveOut {
            return Err(LeftOut::TransferSyntax.into());
        } else if viewer_dicom_core::is_video(&syntax) {
            return Err(LeftOut::Video.into());
        } else {
            let source = match bytes.take() {
                Some(bytes) => bytes,
                None => std::fs::read(path).map_err(unreadable)?,
            };
            let data = source.get(head.data as usize..).unwrap_or_default();
            let new = convert::to_explicit(data, &file).ok_or(LeftOut::NotConvertible)?;
            syntax = wire::EXPLICIT_LE.to_owned();
            notes.push(Note::Converted);
            Some(new)
        };
        let good_head = head.preamble
            && head.syntax.as_ref() == Some(&syntax)
            && head.class.as_ref() == Some(&class)
            && head.instance.as_ref() == Some(&instance);
        let new_head = || wire::new_head(&class, &instance, &syntax);
        let content = match data_set {
            Some(data) => Content {
                start: [new_head(), data].concat(),
                rest: None,
            },
            None => {
                let (start, from) = match good_head {
                    true => (Vec::new(), 0),
                    false => {
                        notes.push(Note::NewHeader);
                        (new_head(), head.data)
                    }
                };
                match bytes {
                    Some(bytes) => Content {
                        start: [&start, &bytes[from as usize..]].concat(),
                        rest: None,
                    },
                    None => Content {
                        start,
                        rest: Some((path, from)),
                    },
                }
            }
        };
        Ok(Prepared {
            content,
            file,
            kind,
            class,
            instance,
            syntax,
            notes,
        })
    }

    fn hash_of(&mut self, content: &Content) -> Result<Hash, Failure> {
        let mut source = content.open().map_err(unreadable)?;
        let mut hasher = Sha256::new();
        let mut buffer = std::mem::take(&mut self.buffer);
        let (done, total) = (self.done, self.total);
        let read = pump(&mut *source, &mut buffer, &mut hasher, &mut |_| {
            self.go_on(Stage::Copying, done, total)
        });
        self.buffer = buffer;
        read.map_err(source_failed)?;
        Ok(hasher.finalize().into())
    }

    /// Write a file of the set, read it back and compare. `unchanged` is asked
    /// before the result counts.
    fn write(
        &mut self,
        set: &Path,
        name: String,
        content: &Content,
        unchanged: Option<&dyn Fn() -> Option<()>>,
    ) -> Result<(), Failure> {
        let path = set.join(&name);
        let mut source = content.open().map_err(unreadable)?;
        let written = self.copy_and_check(&path, &mut *source);
        let result = written.and_then(|(size, hash)| match unchanged {
            Some(ask) if ask().is_none() => Err(LeftOut::Changed.into()),
            _ => Ok((size, hash)),
        });
        let (size, hash) = match result {
            Ok(found) => found,
            Err(e) => {
                // The next source uses the same name.
                if let Err(gone) = std::fs::remove_file(&path)
                    && matches!(e, Failure::LeaveOut(_))
                    && gone.kind() != io::ErrorKind::NotFound
                {
                    return Err(Error::io("remove a file of the export")(gone).into());
                }
                return Err(e);
            }
        };
        self.written.push(Written { name, size, hash });
        Ok(())
    }

    fn copy_and_check(
        &mut self,
        path: &Path,
        source: &mut dyn Read,
    ) -> Result<(u64, Hash), Failure> {
        let failed = Error::io("write a file of the export");
        let mut out = self
            .disk
            .create(path)
            .map_err(|e| Failure::Stop(failed(e)))?;
        let mut hasher = Sha256::new();
        let mut buffer = std::mem::take(&mut self.buffer);
        let (mut done, total) = (self.done, self.total);
        let size = pump(source, &mut buffer, &mut hasher, &mut |bytes| {
            out.write_all(bytes).map_err(&failed)?;
            done += bytes.len() as u64;
            self.go_on(Stage::Copying, done, total)
        })
        .map_err(source_failed)?;
        out.sync().map_err(|e| Failure::Stop(failed(e)))?;
        drop(out);
        let hash: Hash = hasher.finalize().into();
        let mut again = Sha256::new();
        let mut file = File::open(path).map_err(|e| Failure::Stop(failed(e)))?;
        let read = pump(&mut file, &mut buffer, &mut again, &mut |_| {
            self.go_on(Stage::Copying, done, total)
        });
        self.buffer = buffer;
        read?;
        if Hash::from(again.finalize()) != hash {
            return Err(Error::Damaged.into());
        }
        Ok((size, hash))
    }

    fn write_iso(&mut self, set: &Path, path: &Path) -> Result<PathBuf> {
        let entries: Vec<_> = self
            .written
            .iter()
            .map(|w| iso::Entry {
                name: w.name.clone(),
                size: w.size,
            })
            .collect();
        let plan = Plan::new(&entries, SystemTime::now())?;
        self.require(set, plan.size() + CLUSTER)?;
        let failed = Error::io("write the ISO image");
        let mut out = self.disk.create(path).map_err(&failed)?;
        plan.write_start(FILE_SET_ID, &mut *out).map_err(&failed)?;
        let total = plan.size();
        let mut done = plan.offset(0);
        for file in &entries {
            let mut hasher = Sha256::new();
            let mut source = open_part(set, &file.name)?;
            let mut buffer = std::mem::take(&mut self.buffer);
            let size = pump(&mut source, &mut buffer, &mut hasher, &mut |bytes| {
                out.write_all(bytes).map_err(&failed)?;
                done += bytes.len() as u64;
                self.go_on(Stage::Packing, done, total)
            })?;
            self.buffer = buffer;
            if size != file.size {
                return Err(Error::Damaged);
            }
            iso::write_padding(&mut *out, size).map_err(&failed)?;
        }
        out.sync().map_err(&failed)?;
        drop(out);
        let mut image = File::open(path).map_err(&failed)?;
        if image.metadata().map_err(&failed)?.len() != total {
            return Err(Error::Damaged);
        }
        let mut done = 0;
        for (i, file) in entries.iter().enumerate() {
            image
                .seek(SeekFrom::Start(plan.offset(i)))
                .map_err(&failed)?;
            self.compare(i, &mut (&mut image).take(file.size), &mut done)?;
        }
        Ok(path.to_owned())
    }

    fn write_zip(&mut self, set: &Path, path: &Path, password: Option<&str>) -> Result<PathBuf> {
        let failed = Error::io("write the zip file");
        let zip_failed = |e: zip::result::ZipError| failed(e.into());
        let mut out = ZipWriter::new(self.disk.create(path).map_err(&failed)?);
        let names: Vec<_> = self
            .written
            .iter()
            .map(|w| (w.name.clone(), w.size))
            .collect();
        let total = names.iter().map(|(_, size)| size).sum();
        let mut done = 0;
        for (name, size) in &names {
            // Compression can add a little, so the limit is below 4 GiB.
            let mut options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .large_file(*size > 4_000_000_000);
            if let Some(password) = password {
                options = options.with_aes_encryption(AesMode::Aes256, password);
            }
            out.start_file(name.as_str(), options).map_err(zip_failed)?;
            let mut source = open_part(set, name)?;
            let mut buffer = std::mem::take(&mut self.buffer);
            let mut hasher = Sha256::new();
            pump(&mut source, &mut buffer, &mut hasher, &mut |bytes| {
                out.write_all(bytes).map_err(&failed)?;
                done += bytes.len() as u64;
                self.go_on(Stage::Packing, done, total)
            })?;
            self.buffer = buffer;
        }
        let mut out = out.finish().map_err(zip_failed)?;
        out.sync().map_err(&failed)?;
        drop(out);
        let file = File::open(path).map_err(&failed)?;
        let mut archive = ZipArchive::new(file).map_err(|_| Error::Damaged)?;
        if archive.len() != names.len() {
            return Err(Error::Damaged);
        }
        let mut done = 0;
        for i in 0..names.len() {
            let mut entry = match password {
                Some(password) => archive.by_index_decrypt(i, password.as_bytes()),
                None => archive.by_index(i),
            }
            .map_err(|_| Error::Damaged)?;
            self.compare(i, &mut entry, &mut done)?;
        }
        Ok(path.to_owned())
    }

    /// Compare what was packed with a file of the set.
    fn compare(&mut self, file: usize, packed: &mut dyn Read, done: &mut u64) -> Result<()> {
        let total = self.written.iter().map(|w| w.size).sum();
        let mut hasher = Sha256::new();
        let mut buffer = std::mem::take(&mut self.buffer);
        pump(packed, &mut buffer, &mut hasher, &mut |bytes| {
            *done += bytes.len() as u64;
            self.go_on(Stage::Checking, *done, total)
        })?;
        self.buffer = buffer;
        // For the last report.
        (self.done, self.total) = (*done, total);
        match Hash::from(hasher.finalize()) == self.written[file].hash {
            true => Ok(()),
            false => Err(Error::Damaged),
        }
    }
}

/// `pump` reports its source with this action, and everything else that fails
/// is on our side.
fn source_failed(e: Error) -> Failure {
    match e {
        Error::Io {
            action: "read a file",
            kind,
        } => LeftOut::Io(kind).into(),
        e => e.into(),
    }
}

fn open_part(set: &Path, name: &str) -> Result<File> {
    let path = name.split('/').fold(set.to_owned(), |p, n| p.join(n));
    File::open(path).map_err(Error::io("read a file of the export"))
}

/// Says what the medium is, for whoever finds it. In ASCII, with line ends for
/// Windows, and without anything about the patients.
fn read_me(report: &Report) -> String {
    let lines = [
        "This medium holds medical images in the DICOM format.".to_owned(),
        String::new(),
        "The file DICOMDIR lists what is in the folder DICOM. Open the DICOMDIR or".to_owned(),
        "import the whole medium with a DICOM viewer. There is no viewer program on".to_owned(),
        "this medium.".to_owned(),
        String::new(),
        format!("Patients: {}", report.patients),
        format!("Studies:  {}", report.studies),
        format!("Series:   {}", report.series),
        format!("Files:    {}", report.files),
        String::new(),
        "The names of files and folders are numbers without a meaning.".to_owned(),
        String::new(),
        format!("Written by viewer-media {}.", env!("CARGO_PKG_VERSION")),
    ];
    lines.map(|l| l + "\r\n").concat()
}
