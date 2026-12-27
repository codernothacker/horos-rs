use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, ToSql, params};
use viewer_types::FrameRef;

use crate::fs::{FileSystem, RealFs};
use crate::grouping::Order;
use crate::inner::{FilesHeld, Inner, Lock, full_path, now};
use crate::store::ImageRow;
use crate::text::fold;
use crate::*;

/// An open study library: a folder with a database and image files.
#[derive(Clone)]
pub struct Library {
    pub(crate) inner: Arc<Inner>,
}

impl Library {
    /// Longest side of a thumbnail in pixels.
    pub const THUMBNAIL_SIZE: u32 = 160;

    /// Whether there is a library in this folder, also one whose database is lost: then there
    /// are its files or the note about its changes. Nothing is opened or made.
    pub fn is_in(folder: impl AsRef<Path>) -> bool {
        let folder = folder.as_ref();
        let files = || {
            let lock = folder.join("library.lock").is_file();
            lock && folder.join(crate::inner::IMAGES).is_dir()
        };
        folder.join(crate::health::DATABASE).is_file()
            || folder.join("library.state").is_file()
            || files()
    }

    /// Open the library in this folder, or create it.
    ///
    /// The folder has to be on a local disk. Work that a crash has cut short
    /// is cleaned up here. Fails with [`Error::InUse`] while another process
    /// has the library open.
    ///
    /// Check [`Self::loss`] afterwards.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(root.as_ref(), Box::new(RealFs))
    }

    /// As [`Self::open`], but wait up to `limit` while the library is open
    /// elsewhere, and fail with [`Error::InUse`] after that. For a program
    /// that starts again while its former process is ending. Blocks.
    pub fn open_within(root: impl AsRef<Path>, limit: Duration) -> Result<Self> {
        let inner = Arc::new(Inner::open(root.as_ref(), Box::new(RealFs), limit, true)?);
        Ok(Self { inner })
    }

    /// The same, but a library of an older version is upgraded without a copy of its
    /// database. The way back to that version is lost then, so ask the user. For when the
    /// others fail with [`Error::NoRoomForCopy`] or [`Error::NoCopy`].
    pub fn open_without_copy(root: impl AsRef<Path>, limit: Duration) -> Result<Self> {
        let inner = Inner::open(root.as_ref(), Box::new(RealFs), limit, false)?;
        let inner = Arc::new(inner);
        Ok(Self { inner })
    }

    /// `Some` if the library was of an older version until it was opened now. Before that, its
    /// database was copied to the folder `backups`.
    pub fn upgraded(&self) -> Option<&Upgraded> {
        self.inner.upgraded.as_ref()
    }

    /// `Some` if the database is damaged or older than the files beside it, for example
    /// because `library.sqlite-wal` was lost. The library is open for reading only then:
    /// it shows what the database still knows, and changes fail with [`Error::ReadOnly`].
    /// Put the missing file back and open it again, or call [`Self::rebuild`].
    pub fn loss(&self) -> Option<Loss> {
        self.inner.loss
    }

    /// Make the database of this library again, from what can still be read of it and the
    /// files in its folder. For when [`Self::loss`] is `Some`; drop the library before.
    ///
    /// No file of an image is changed, replaced or deleted, and the old database is kept in
    /// a folder of its own, see [`Rebuilt::kept`]. Lost are the changes that only the
    /// database had: comments, states, albums, key images, and files that were indexed in
    /// place. Studies that come back count as added now. It may be cut off at any time and
    /// repeated.
    ///
    /// `progress` gets the number of files done, and of all that have to be read.
    pub fn rebuild(
        root: impl AsRef<Path>,
        limit: Duration,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<Rebuilt> {
        Self::rebuild_with(root.as_ref(), &RealFs, limit, &mut progress)
    }

    pub(crate) fn rebuild_with(
        root: &Path,
        fs: &dyn FileSystem,
        limit: Duration,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Rebuilt> {
        let root = full_path(root).map_err(Error::io("find the library folder"))?;
        let lock = Lock::take(&root, limit)?;
        rebuild::rebuild(&root, fs, &lock, progress)
    }

    /// Write all changes to `library.sqlite` itself, so that it does not depend on its log.
    /// Done after imports, and when the last [`Library`] is dropped. For a program that may
    /// end before that.
    pub fn checkpoint(&self) {
        if self.loss().is_none() {
            self.inner.checkpoint();
        }
    }

    /// Make a copy of the database, without the images, in the folder `backups` of the library.
    /// [`Self::rebuild`] uses it when the database is lost. Does nothing when the newest copy
    /// is younger than `age` or has everything. Four copies are kept: of the last three days
    /// with changes, and one that is up to two weeks old. Each is checked before it counts.
    ///
    /// The library can be used meanwhile, but it takes time, so call it from a background
    /// thread. The copies hold patient names like the database.
    pub fn back_up(&self, age: Duration, cancel: &AtomicBool) -> Result<BackedUp> {
        if self.loss().is_some() {
            return Ok(BackedUp::NotNeeded);
        }
        backup::back_up(&self.inner.root, &*self.inner.fs, age, cancel)
    }

    /// Bytes free on the drive of the library.
    pub fn available_space(&self) -> Result<u64> {
        self.inner.available_space()
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Files put here are imported by [`Self::watch_incoming`]. The network
    /// receiver should store here too, so that nothing is lost in a crash.
    pub fn incoming_dir(&self) -> PathBuf {
        self.inner.root.join("incoming")
    }

    // Import

    /// Import files and folders with everything inside them.
    pub fn import(&self, sources: Vec<PathBuf>, options: ImportOptions) -> Result<ImportJob> {
        pipeline::import(Arc::clone(&self.inner), sources, &options)
    }

    /// Import what appears in [`Self::incoming_dir`] until cancelled. Each
    /// file is deleted once its data is safely recorded: as an image, as a
    /// conflict (see [`Self::conflicts`]), or because the library has the same
    /// data already. A known SOP Instance UID alone is not enough. Files that
    /// cannot be read go to the quarantine folder. The watch ends when the disk is
    /// full, leaving all files where they are.
    pub fn watch_incoming(&self, options: WatchOptions) -> Result<ImportJob> {
        pipeline::watch(Arc::clone(&self.inner), options)
    }

    /// Import one complete file received from the network. The library takes
    /// it over: it is deleted once its data is safely recorded, or moved to
    /// the quarantine folder. On an error it is still where it was.
    ///
    /// When its SOP Instance UID is in the study already, the two files are
    /// compared. With the same data it is [`Received::Duplicate`]. Otherwise,
    /// or when there is any doubt, both files are kept and it is
    /// [`Received::Conflict`]; see [`Self::conflicts`].
    pub fn import_received(&self, path: &Path) -> Result<Received> {
        pipeline::receive(&self.inner, path)
    }

    pub fn quarantined(&self) -> Result<Vec<QuarantineEntry>> {
        let db = self.inner.read();
        let mut query = db
            .prepare_cached("SELECT id, original_name, reason, date FROM quarantine ORDER BY id")?;
        let rows = query.query_map([], |r| {
            let id = r.get(0)?;
            Ok(QuarantineEntry {
                id,
                path: self.inner.quarantine_path(id),
                original_name: r.get(1)?,
                reason: r.get(2)?,
                date: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_quarantined(&self, id: QuarantineId) -> Result<()> {
        match self.inner.remove_file(&self.inner.quarantine_path(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(Error::io("delete a quarantined file")(e));
            }
            _ => {}
        }
        self.change(
            "quarantined file",
            "DELETE FROM quarantine WHERE id = ?1",
            params![id],
        )
    }

    // Conflicts

    /// Files that differ from the image with their SOP Instance UID in the
    /// same study, oldest first. The image stays in use until [`Self::use_new`]
    /// is called.
    pub fn conflicts(&self) -> Result<Vec<Conflict>> {
        conflict::list(&self.inner)
    }

    /// Compare the image in use with a conflicting file. Reads both files and
    /// may decode all their frames, so call it from a background thread.
    pub fn differences(&self, conflict: ConflictId) -> Result<Differences> {
        conflict::differences(&self.inner, conflict)
    }

    /// Use the conflicting file instead of the image. The two change places:
    /// the old file becomes a conflict, so this can be undone. Key images,
    /// comments and albums are kept. If anything fails, nothing has changed.
    pub fn use_new(&self, conflict: ConflictId) -> Result<Replaced> {
        conflict::use_new(&self.inner, conflict)
    }

    /// Delete a conflicting file for good. One indexed in place is only
    /// forgotten.
    pub fn discard(&self, conflict: ConflictId) -> Result<()> {
        conflict::discard(&self.inner, conflict)
    }

    // Queries

    pub fn studies(&self, query: &StudyQuery) -> Result<StudyPage> {
        search::studies(&self.inner.read(), query, now())
    }

    /// The first study of the next patient below that study in the list of the query, on
    /// whatever page, or of the one above. Studies of one patient need not be together.
    pub fn other_patient(
        &self,
        query: &StudyQuery,
        study: StudyId,
        below: bool,
    ) -> Result<Option<StudyId>> {
        search::other_patient(&self.inner.read(), query, study, below, now())
    }

    /// The first study in the list of the query whose patient has a name that begins like this,
    /// without looking at case and accents, and its place on all pages.
    pub fn first_named(&self, query: &StudyQuery, typed: &str) -> Result<Option<(u32, StudyId)>> {
        search::first_named(&self.inner.read(), query, typed, now())
    }

    /// Images of all studies that the query finds, on all pages. It looks at every image, so it
    /// takes longer than a page of the list. Other queries go on in between.
    pub fn count_frames(&self, query: &StudyQuery) -> Result<u64> {
        let studies = search::matching(&self.inner.read(), query, now())?;
        let mut frames = 0;
        for some in studies.chunks(200) {
            frames += search::frames_of(&self.inner.read(), some)?;
        }
        Ok(frames)
    }

    /// This study and all others of the same patient, latest first. Only this one when it names
    /// nobody.
    pub fn studies_of_patient(&self, study: StudyId) -> Result<Vec<StudyRow>> {
        search::of_patient(&self.inner.read(), study)
    }

    /// Those of these patients whose name another patient has as well, without looking at case
    /// and accents. A missing name is not one.
    pub fn namesakes(&self, patients: &[PatientId]) -> Result<Vec<PatientId>> {
        search::namesakes(&self.inner.read(), patients)
    }

    /// From now on these patients are one person: one entry in a list of patients, one history,
    /// and earlier studies of each other. Those that a patient was joined with before come
    /// along. The user has to say so, after a look at all names, IDs and birth dates.
    ///
    /// Files and rows stay as they are: each study keeps the name, the ID and the birth date of
    /// its files, and what is sent, exported, reported or anonymised has only these. New images
    /// are of the person when their patient is one of these. [`Self::part_patient`] undoes it.
    ///
    /// All spellings of a patient have to be named, so that nobody agrees to one that was not
    /// shown.
    pub fn join_patients(&self, patients: &[PatientId]) -> Result<()> {
        person::join(&self.inner, patients)
    }

    /// This patient is alone again. The others stay one person.
    pub fn part_patient(&self, patient: PatientId) -> Result<()> {
        person::part(&self.inner, patient)
    }

    /// The patient of this study as its files have it, and then the others that are the same
    /// person.
    pub fn spellings(&self, study: StudyId) -> Result<Vec<Spelling>> {
        person::spellings(&self.inner.read(), study)
    }

    /// Patients that may be the person of this study, the most likely first: two of the ID,
    /// the birth date and the sound of the name are the same. Each with all of its
    /// spellings. Only for a question to the user.
    pub fn alike_patients(&self, study: StudyId, most: usize) -> Result<Vec<Vec<Spelling>>> {
        person::candidates(&self.inner.read(), study, most)
    }

    /// What comments are made of when files are imported, from now on and until the library is
    /// closed. Nothing by default.
    pub fn set_comment_rule(&self, rule: CommentRule) {
        self.inner.set_comments(rule);
    }

    /// Show other studies in this one from now on, as one study. The files, the patients and
    /// everything that is known of each stay as they are, so [`Self::unmerge`] brings back what
    /// was there before. Images that arrive later for any of them are found in it too. A study
    /// that was merged itself brings its parts along.
    ///
    /// The studies can be of different patients: ask the user before, see
    /// [`StudyRow::merged_patients`]. Nothing is changed when one is locked.
    ///
    /// The number of a part goes on naming that part alone in all calls here, and is what
    /// imports report; see [`Self::shown_in`]. The number of the study that is shown stands for
    /// all of them.
    pub fn merge_studies(&self, into: StudyId, others: &[StudyId]) -> Result<()> {
        merge::merge(&self.inner, into, others)
    }

    /// Take these parts out again, see [`Self::parts`]. What was added to the shown study
    /// since then, such as its status and its comment, stays with that one.
    pub fn unmerge(&self, parts: &[StudyId]) -> Result<()> {
        merge::undo(&self.inner, parts)
    }

    /// What was merged into this study, first merged first.
    pub fn parts(&self, study: StudyId) -> Result<Vec<StudyPart>> {
        merge::parts(&self.inner.read(), study)
    }

    /// The study that this one is shown in; itself when it is not merged.
    pub fn shown_in(&self, study: StudyId) -> StudyId {
        let found = merge::shown(&self.inner.read(), study);
        found.ok().flatten().unwrap_or(study)
    }

    /// As [`Self::study`], without what is merged into it.
    pub fn separate_study(&self, study: StudyId) -> Result<Option<StudyRow>> {
        search::separate(&self.inner.read(), study)
    }

    /// `None` when it does not exist.
    pub fn study(&self, study: StudyId) -> Result<Option<StudyRow>> {
        search::study(&self.inner.read(), study)
    }

    /// Studies with this Study Instance UID; empty when there are none.
    ///
    /// Normally there is one. There are several when files with one UID name
    /// different patients. All are returned, oldest first; compare the patient
    /// before choosing.
    pub fn studies_by_study_instance_uid(&self, uid: &str) -> Result<Vec<StudyRow>> {
        search::studies_by_uid(&self.inner.read(), uid)
    }

    /// Earlier studies with the same patient ID and a modality in common, latest first. Empty
    /// when the study has no date or no patient ID. Names and birth dates may differ, see
    /// [`crate::PatientDifference`].
    pub fn earlier_studies(&self, study: StudyId, limit: usize) -> Result<Vec<StudyRow>> {
        earlier::earlier(&self.inner.read(), study, limit)
    }

    /// All other studies of the patient, of any kind and date, the newest first and those
    /// without a date last. The patient is the same by the rule of [`Self::earlier_studies`].
    pub fn other_studies(&self, study: StudyId, limit: usize) -> Result<Vec<StudyRow>> {
        earlier::others(&self.inner.read(), study, limit)
    }

    /// Modalities in the library, sorted, for a filter menu.
    pub fn modalities(&self) -> Result<Vec<String>> {
        let db = self.inner.read();
        let mut query = db.prepare_cached(
            "SELECT DISTINCT modality FROM series WHERE modality <> '' ORDER BY 1",
        )?;
        let rows = query.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Display series by series number, then by their first instance number.
    pub fn series(&self, study: StudyId) -> Result<Vec<SeriesRow>> {
        Ok(self
            .series_with_frames(study)?
            .into_iter()
            .map(|s| s.0)
            .collect())
    }

    /// Frames in display order: by position along the slice normal when every
    /// frame has a different one, from the end where the instance numbers
    /// begin, else by instance number. Reports and other
    /// objects without pixels are left out.
    pub fn frames(&self, series: SeriesId) -> Result<Vec<FrameRef>> {
        let entries = self.frame_entries(series)?;
        Ok(entries.into_iter().map(|e| e.source).collect())
    }

    /// As [`Self::frames`], with what is needed to flag key images.
    pub fn frame_entries(&self, series: SeriesId) -> Result<Vec<FrameEntry>> {
        self.entries_by(series, Order::Now)
    }

    /// The order that versions before had, which never looked at the direction
    /// of the instance numbers. For places in a series that they have stored.
    pub fn frame_entries_before(&self, series: SeriesId) -> Result<Vec<FrameEntry>> {
        self.entries_by(series, Order::Before)
    }

    fn entries_by(&self, series: SeriesId, rule: Order) -> Result<Vec<FrameEntry>> {
        let db = self.inner.read();
        let study: Option<StudyId> = db
            .prepare_cached("SELECT study FROM series WHERE id = ?1")?
            .query_row([series], |r| r.get(0))
            .optional()?;
        let keys = store::keys_of(&db, study.ok_or(Error::NotFound("series"))?)?;
        let images = self.images(&db, "series", series.0)?;
        let images: Vec<_> = images.iter().collect();
        Ok(store::entries_by(&images, &keys, rule))
    }

    /// Key images of a study, by series and display order.
    pub fn key_images(&self, study: StudyId) -> Result<Vec<FrameEntry>> {
        let series = self.series_with_frames(study)?;
        let frames = series.into_iter().flat_map(|s| s.1);
        Ok(frames.filter(|f| f.key_image).collect())
    }

    /// Every file of a study, once each. Those of studies that were merged into it come after
    /// its own, and name the study they belong to. Unlike [`Self::frames`] this has the
    /// reports, documents, presentation states and other objects without
    /// pixels, so use it to send or export a study.
    pub fn study_files(&self, study: StudyId) -> Result<Vec<StoredFile>> {
        let managed = |id| self.inner.file_path(id);
        let db = self.inner.read();
        let mut files = Vec::new();
        for study in merge::members(&db, study)? {
            files.extend(store::files_where(&db, "i.study", &study, &managed)?);
        }
        if files.is_empty() {
            return Err(Error::NotFound("study"));
        }
        Ok(files)
    }

    /// As [`Self::study_files`], with the files of each study that was merged into it on their
    /// own, so that they can be handed on as what they are.
    pub fn files_by_study(&self, study: StudyId) -> Result<Vec<(StudyId, Vec<StoredFile>)>> {
        let mut out: Vec<(StudyId, Vec<StoredFile>)> = Vec::new();
        for file in self.study_files(study)? {
            match out.last_mut().filter(|s| s.0 == file.study) {
                Some(study) => study.1.push(file),
                None => out.push((file.study, vec![file])),
            }
        }
        Ok(out)
    }

    /// As [`Self::study_files`], for one display series.
    pub fn series_files(&self, series: SeriesId) -> Result<Vec<StoredFile>> {
        self.files("series", "i.series", &series)
    }

    /// For everybody who reads places of files and opens them later. Files that are compressed
    /// or decompressed meanwhile stay in their old places too until this is dropped.
    pub fn hold_files(&self) -> FilesHeld {
        FilesHeld::new(&self.inner)
    }

    /// The file of one image, or other object.
    pub fn image_file(&self, image: ImageId) -> Result<StoredFile> {
        let mut files = self.files("image", "i.id", &image)?;
        files.pop().ok_or(Error::NotFound("image"))
    }

    /// Give images files with other pixel data and the same content, for example compressed
    /// without loss. Each new file is compared with the old one before it takes its place;
    /// linked files, locked studies and everything that does not come out the same stay as they
    /// are. `progress` gets the number of files that were looked at.
    ///
    /// The paths of the frames change, and the old files go. A view of the study has to read
    /// its frames again.
    pub fn recode<W: Send>(
        &self,
        images: &[ImageId],
        min_free: u64,
        how: &dyn Recoder<W>,
        cancel: &AtomicBool,
        progress: &(dyn Fn(usize) + Sync),
    ) -> Result<RecodeReport<W>> {
        recode::run(&self.inner, images, min_free, how, cancel, progress)
    }

    /// Files with this SOP Instance UID; empty when there are none.
    ///
    /// Normally there is one. The library keeps a UID once per study, so there
    /// are several when files with one UID belong to different studies, or to
    /// one Study Instance UID with different patients. All are returned,
    /// oldest study first; compare the study before choosing.
    pub fn files_by_sop_instance_uid(&self, uid: &str) -> Result<Vec<StoredFile>> {
        if uid.starts_with(parse::CONTENT_ID) {
            return Ok(Vec::new());
        }
        let managed = |id| self.inner.file_path(id);
        store::files_where(&self.inner.read(), "i.sop_uid", &uid, &managed)
    }

    /// Texts from another program, in the order they came.
    pub fn notes(&self, study: StudyId) -> Result<Vec<StudyNote>> {
        let db = self.inner.read();
        let sql = "SELECT title, text FROM study_note WHERE study = ?1 ORDER BY id";
        let mut query = db.prepare_cached(sql)?;
        let mut notes = Vec::new();
        for study in merge::members(&db, study)? {
            let rows = query.query_map([study], |r| {
                Ok(StudyNote {
                    title: r.get(0)?,
                    text: r.get(1)?,
                })
            })?;
            for note in rows {
                notes.push(note?);
            }
        }
        Ok(notes)
    }

    /// Files that belong to a study but are not DICOM, oldest first.
    pub fn attachments(&self, study: StudyId) -> Result<Vec<Attachment>> {
        let members = merge::members(&self.inner.read(), study)?;
        let mut all = Vec::new();
        for study in members {
            all.extend(self.attachments_where("study", study.0)?);
        }
        Ok(all)
    }

    /// A read-only copy with the name of the attachment, to open it in another program. It is
    /// deleted when the library is opened the next time.
    pub fn copy_attachment(&self, attachment: AttachmentId) -> Result<PathBuf> {
        let mut found = self.attachments_where("id", attachment.0)?;
        let found = found.pop().ok_or(Error::NotFound("attachment"))?;
        self.inner.copy_attachment(&found)
    }

    // Changes

    /// Keep a copy of a file with the study. `name` is shown to the user; what a file system
    /// refuses in it is replaced. `false` when the study has the same file already.
    pub fn attach(&self, study: StudyId, source: &Path, name: &str) -> Result<bool> {
        self.inner.attach(study, source, name)
    }

    /// Fill in what another program knew, all in one step: after an error nothing has changed.
    /// Values that the library has already are never replaced. Gives the outcome of each.
    pub fn fill_in(&self, values: &[Annotation]) -> Result<Vec<Filled>> {
        self.inner.write(|tx| {
            let filled = values.iter().map(|v| annotate::fill_in(tx, v));
            filled.collect()
        })
    }

    /// Remember that the study was opened now.
    pub fn mark_opened(&self, study: StudyId) -> Result<()> {
        self.change(
            "study",
            "UPDATE study SET date_opened = ?2 WHERE id = ?1",
            params![study, now()],
        )
    }

    pub fn set_status(&self, study: StudyId, status: StudyStatus) -> Result<()> {
        self.change(
            "study",
            "UPDATE study SET status = ?2 WHERE id = ?1",
            params![study, status as i64],
        )
    }

    pub fn set_study_comment(&self, study: StudyId, comment: &str) -> Result<()> {
        self.change(
            "study",
            "UPDATE study SET comment = ?2, comment_fold = ?3, comment_by = 1 WHERE id = ?1",
            params![study, comment, fold(comment)],
        )
    }

    /// One of the comments 2 to 4 of Horos, instead of the one that was there. Empty takes it
    /// away.
    pub fn set_more_comment(&self, study: StudyId, number: u32, comment: &str) -> Result<()> {
        if !(2..=4).contains(&number) {
            return Err(Error::NotFound("comment"));
        }
        let title = format!("Comment {number}");
        self.inner.write(|tx| {
            let known = "SELECT EXISTS (SELECT 1 FROM study WHERE id = ?1)";
            if !tx.query_row(known, [study], |r| r.get(0))? {
                return Err(Error::NotFound("study"));
            }
            tx.execute(
                "DELETE FROM study_note WHERE study = ?1 AND title = ?2",
                params![study, title],
            )?;
            if !comment.is_empty() {
                tx.execute(
                    "INSERT INTO study_note (study, title, text) VALUES (?1, ?2, ?3)",
                    params![study, title, comment],
                )?;
            }
            Ok(())
        })
    }

    /// Looks into one file of each study for what earlier versions of the library did not
    /// keep. Can take long after such a version, and is nothing afterwards. Gives the number
    /// of studies that were completed.
    pub fn complete(&self, cancel: &AtomicBool) -> Result<usize> {
        const AT_ONCE: usize = 50;
        let mut done = 0;
        loop {
            let studies: Vec<StudyId> = {
                let db = self.inner.read();
                let sql = "SELECT id FROM study WHERE performing IS NULL OR study_id IS NULL
                           ORDER BY id DESC LIMIT ?1";
                let mut query = db.prepare_cached(sql)?;
                let ids = query.query_map([AT_ONCE as i64], |r| r.get(0))?;
                ids.collect::<rusqlite::Result<_>>()?
            };
            if studies.is_empty() {
                return Ok(done);
            }
            let mut values = Vec::with_capacity(studies.len());
            for study in studies {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(done);
                }
                // One that was just deleted has none.
                let files = self.study_files(study).unwrap_or_default();
                let path = files.first().map(|f| f.path.clone());
                values.push((
                    study,
                    path.map(|p| parse::later_values(&p)).unwrap_or_default(),
                ));
            }
            self.inner.write(|tx| {
                let mut set = tx.prepare_cached(
                    "UPDATE study SET performing = ifnull(performing, ?2),
                        study_id = ifnull(study_id, ?3) WHERE id = ?1",
                )?;
                for (study, [performing, study_id]) in &values {
                    set.execute(params![study, performing, study_id])?;
                }
                Ok(())
            })?;
            done += values.len();
        }
    }

    pub fn set_series_comment(&self, series: SeriesId, comment: &str) -> Result<()> {
        self.change(
            "series",
            "UPDATE series SET comment = ?2, comment_by = 1 WHERE id = ?1",
            params![series, comment],
        )
    }

    /// Locked studies cannot be deleted or merged. Unlocking takes the lock from all that are
    /// merged into it too.
    pub fn set_locked(&self, study: StudyId, locked: bool) -> Result<()> {
        self.change(
            "study",
            "UPDATE study SET locked = ?2 WHERE id = ?1 OR (merged_root = ?1 AND NOT ?2)",
            params![study, locked],
        )
    }

    pub fn set_key_image(&self, image: ImageId, frame: u32, key: bool) -> Result<()> {
        self.set_key_images([(image, frame)], key)
    }

    /// All of them, or none when one is not there.
    pub fn set_key_images(
        &self,
        images: impl IntoIterator<Item = (ImageId, u32)>,
        key: bool,
    ) -> Result<()> {
        self.inner.write(|tx| {
            let mut known = tx.prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM image WHERE id = ?1 AND frames > ?2)",
            )?;
            let mut set = tx.prepare_cached(if key {
                "INSERT OR IGNORE INTO key_image (image, frame) VALUES (?1, ?2)"
            } else {
                "DELETE FROM key_image WHERE image = ?1 AND frame = ?2"
            })?;
            for (image, frame) in images {
                if !known.query_row(params![image, frame], |r| r.get(0))? {
                    return Err(Error::NotFound("frame"));
                }
                set.execute(params![image, frame])?;
            }
            Ok(())
        })
    }

    // Albums

    /// Albums in the order they were made, with the number of studies.
    pub fn albums(&self) -> Result<Vec<Album>> {
        let db = self.inner.read();
        let mut query = db.prepare_cached("SELECT id, name, filter FROM album ORDER BY id")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, name, filter)| {
                let kind = search::album_kind(filter);
                let study_count = search::count_album(&db, id, &kind, now())?;
                Ok(Album {
                    id,
                    name,
                    kind,
                    study_count,
                })
            })
            .collect()
    }

    pub fn create_album(&self, name: &str) -> Result<AlbumId> {
        self.insert_album(name, None)
    }

    pub fn create_smart_album(&self, name: &str, filter: &StudyFilter) -> Result<AlbumId> {
        self.insert_album(name, Some(filter))
    }

    pub fn rename_album(&self, album: AlbumId, name: &str) -> Result<()> {
        self.change(
            "album",
            "UPDATE album SET name = ?2 WHERE id = ?1",
            params![album, name],
        )
    }

    pub fn set_album_filter(&self, album: AlbumId, filter: &StudyFilter) -> Result<()> {
        let json = serde_json::to_string(filter).map_err(|_| Error::Filter)?;
        self.inner.write(|tx| {
            expect_album(tx, album, true)?;
            tx.execute(
                "UPDATE album SET filter = ?2 WHERE id = ?1",
                params![album, json],
            )?;
            Ok(())
        })
    }

    /// Deletes the album, not its studies.
    pub fn delete_album(&self, album: AlbumId) -> Result<()> {
        self.change("album", "DELETE FROM album WHERE id = ?1", params![album])
    }

    pub fn add_to_album(&self, album: AlbumId, studies: &[StudyId]) -> Result<()> {
        self.inner.write(|tx| {
            expect_album(tx, album, false)?;
            for study in studies {
                let known: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM study WHERE id = ?1)",
                    [study],
                    |r| r.get(0),
                )?;
                if !known {
                    return Err(Error::NotFound("study"));
                }
                tx.execute(
                    "INSERT OR IGNORE INTO album_study (album, study) VALUES (?1, ?2)",
                    params![album, study],
                )?;
            }
            Ok(())
        })
    }

    pub fn remove_from_album(&self, album: AlbumId, studies: &[StudyId]) -> Result<()> {
        self.inner.write(|tx| {
            expect_album(tx, album, false)?;
            for study in &merge::with_members(tx, studies)? {
                tx.execute(
                    "DELETE FROM album_study WHERE album = ?1 AND study = ?2",
                    params![album, study],
                )?;
            }
            Ok(())
        })
    }

    // Deletion

    /// Delete studies and the copies the library made, also the conflicts with
    /// their images. Files indexed in place
    /// stay on disk. If any study is locked, nothing is deleted.
    pub fn delete_studies(&self, studies: &[StudyId]) -> Result<DeleteReport> {
        clean::delete_studies(&self.inner, studies)
    }

    /// As [`Self::delete_studies`]. A study without series left is deleted.
    pub fn delete_series(&self, series: &[SeriesId]) -> Result<DeleteReport> {
        clean::delete_series(&self.inner, series)
    }

    /// Studies that the policy allows to delete, longest unused first.
    /// Deletes nothing.
    pub fn propose_autoclean(&self, policy: &AutocleanPolicy) -> Result<Vec<CleanCandidate>> {
        clean::propose(&self.inner, policy)
    }

    /// Delete the given studies, except those that are now locked, in a manual
    /// album, or have conflicts.
    pub fn apply_autoclean(&self, studies: &[StudyId]) -> Result<CleanReport> {
        clean::apply(&self.inner, studies)
    }

    // Thumbnails

    /// Small picture of a frame at its default window, at most
    /// [`Self::THUMBNAIL_SIZE`] pixels wide and high. Kept on disk; the first
    /// call decodes the frame, so call it from a background thread.
    pub fn thumbnail(&self, image: ImageId, frame: u32) -> Result<Thumbnail> {
        thumbs::thumbnail(
            &self.inner,
            image,
            frame,
            Self::THUMBNAIL_SIZE,
            &thumbs::no_videos,
        )
    }

    /// Picture for a whole series, made as by [`Self::thumbnail`]: its middle
    /// frame, or when that cannot be decoded the nearest one that can, of at
    /// most five. Frames that failed are remembered for a day, so asking again
    /// is cheap. [`Error::Decode`] when all of them failed, and
    /// [`Error::NotFound`] when there are no pixels. `videos` decodes the frames
    /// of videos. [`Error::Video`] when one cannot be played; that is not
    /// remembered.
    pub fn series_thumbnail(&self, series: SeriesId, videos: Videos) -> Result<SeriesThumbnail> {
        let frames = self.frame_entries(series)?;
        thumbs::series_thumbnail(&self.inner, &frames, Self::THUMBNAIL_SIZE, videos)
    }

    /// A frame at its default window, not enlarged, at most `size` pixels wide and high. Not
    /// kept, so decoded with each call.
    pub fn frame_picture(
        &self,
        image: ImageId,
        frame: u32,
        size: u32,
        videos: Videos,
    ) -> Result<Thumbnail> {
        thumbs::frame_picture(&self.inner, image, frame, size, videos)
    }

    /// The picture that was kept for a series by [`Self::keep_large_picture`] with the same
    /// `version`, as long as the series has the same files.
    pub fn large_picture(&self, series: SeriesId, version: u32) -> Result<Option<LargePicture>> {
        thumbs::large_picture(&self.inner, series, version)
    }

    /// Says which files a series has now, for [`Self::keep_large_picture`].
    pub fn content_of(&self, series: SeriesId) -> Result<SeriesContent> {
        thumbs::content_of(&self.inner, series)
    }

    /// Keeps a picture that the caller made from a series, for example in 3D, beside the
    /// thumbnails. It is a cache: it is deleted with the images, replaces the one before,
    /// and is not kept when `content` is not what the series has now.
    pub fn keep_large_picture(
        &self,
        series: SeriesId,
        version: u32,
        content: &SeriesContent,
        picture: &LargePicture,
    ) {
        thumbs::keep_large_picture(&self.inner, series, version, content, picture);
    }

    fn attachments_where(&self, column: &'static str, value: i64) -> Result<Vec<Attachment>> {
        let db = self.inner.read();
        let mut query = db.prepare_cached(&format!(
            "SELECT id, study, name, size, date FROM attachment WHERE {column} = ?1 ORDER BY id"
        ))?;
        let rows = query.query_map([value], |r| {
            let id = r.get(0)?;
            Ok(Attachment {
                id,
                study: r.get(1)?,
                name: r.get(2)?,
                size: r.get::<_, i64>(3)? as u64,
                date: r.get(4)?,
                path: self.inner.attachment_path(id),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn files(
        &self,
        what: &'static str,
        condition: &'static str,
        id: &dyn ToSql,
    ) -> Result<Vec<StoredFile>> {
        let managed = |id| self.inner.file_path(id);
        let files = store::files_where(&self.inner.read(), condition, id, &managed)?;
        if files.is_empty() {
            return Err(Error::NotFound(what));
        }
        Ok(files)
    }

    fn images(&self, db: &Connection, column: &'static str, value: i64) -> Result<Vec<ImageRow>> {
        store::images_where(db, column, value, &|id| self.inner.file_path(id))
    }

    fn change(&self, what: &'static str, sql: &str, args: &[&dyn ToSql]) -> Result<()> {
        self.inner.write(|tx| match tx.execute(sql, args)? {
            0 => Err(Error::NotFound(what)),
            _ => Ok(()),
        })
    }

    fn insert_album(&self, name: &str, filter: Option<&StudyFilter>) -> Result<AlbumId> {
        let json = filter.map(serde_json::to_string).transpose();
        let json = json.map_err(|_| Error::Filter)?;
        self.inner.write(|tx| {
            tx.execute(
                "INSERT INTO album (name, filter) VALUES (?1, ?2)",
                params![name, json],
            )?;
            Ok(AlbumId(tx.last_insert_rowid()))
        })
    }

    fn series_with_frames(&self, study: StudyId) -> Result<Vec<(SeriesRow, Vec<FrameEntry>)>> {
        let db = self.inner.read();
        // One state for all queries, whatever is imported meanwhile.
        let db = db.unchecked_transaction()?;
        let mut all = Vec::new();
        for part in merge::members(&db, study)? {
            let from = if part == study {
                None
            } else {
                merge::from(&db, part)?.map(Arc::new)
            };
            for (mut row, frames) in self.series_of_one(&db, part)? {
                row.study = study;
                row.merged_from.clone_from(&from);
                all.push((row, frames));
            }
        }
        Ok(all)
    }

    fn series_of_one(
        &self,
        db: &Connection,
        study: StudyId,
    ) -> Result<Vec<(SeriesRow, Vec<FrameEntry>)>> {
        let keys = store::keys_of(db, study)?;
        let images = self.images(db, "study", study.0)?;
        let mut of_series: HashMap<SeriesId, Vec<&ImageRow>> = HashMap::new();
        // Display series that each real series is spread over.
        let mut spread: HashMap<&str, HashSet<SeriesId>> = HashMap::new();
        for image in &images {
            of_series.entry(image.series).or_default().push(image);
            if let Some(uid) = &image.series_uid {
                spread.entry(uid).or_default().insert(image.series);
            }
        }
        let mut query = db.prepare_cached(
            "SELECT id, label, modality, number, description, protocol, date, time, comment,
                (SELECT count(*) FROM series o WHERE o.study = s.study AND o.key = s.key),
                key
             FROM series s WHERE study = ?1
             ORDER BY number IS NULL, number,
                (SELECT min(instance_number) FROM image i WHERE i.series = s.id), id",
        )?;
        let mut parts: HashMap<String, u32> = HashMap::new();
        let mut rows = query.query([study])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            let images = of_series.remove(&id).unwrap_or_default();
            let mut uids: Vec<String> = Vec::new();
            for uid in images.iter().filter_map(|i| i.series_uid.as_ref()) {
                if !uids.contains(uid) {
                    uids.push(uid.clone());
                }
            }
            uids.sort();
            let frames = store::entries(&images, &keys);
            let mut label = Vec::new();
            if uids.len() > 1 || uids.iter().any(|u| spread[u.as_str()].len() > 1) {
                label.push(r.get::<_, String>(1)?);
            }
            if r.get::<_, i64>(9)? > 1 {
                // Numbered as listed, not in the order files arrived.
                let part = parts.entry(r.get(10)?).or_insert(0);
                *part += 1;
                label.push(format!("Part {part}"));
            }
            label.retain(|l| !l.is_empty());
            let row = SeriesRow {
                id,
                study,
                merged_from: None,
                series_instance_uids: uids,
                split_label: label.join(", "),
                modality: r.get(2)?,
                series_number: r.get(3)?,
                description: r.get(4)?,
                protocol: r.get(5)?,
                date: r.get(6)?,
                time: r.get(7)?,
                comment: r.get(8)?,
                image_count: images.len() as u32,
                frame_count: frames.len() as u32,
                key_image_count: frames.iter().filter(|f| f.key_image).count() as u32,
                representative: frames.get(frames.len() / 2).cloned(),
            };
            out.push((row, frames));
        }
        Ok(out)
    }

    /// With replaceable file operations, for tests.
    pub(crate) fn open_with(root: &Path, fs: Box<dyn FileSystem>) -> Result<Self> {
        let inner = Arc::new(Inner::open(root, fs, Duration::ZERO, true)?);
        Ok(Self { inner })
    }
}

fn expect_album(db: &Connection, album: AlbumId, smart: bool) -> Result<()> {
    let found: Option<bool> = db
        .query_row(
            "SELECT filter IS NOT NULL FROM album WHERE id = ?1",
            [album],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        None => Err(Error::NotFound("album")),
        Some(found) if found != smart => Err(Error::WrongAlbumKind),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
impl Library {
    /// SQLite then reports a full disk.
    pub(crate) fn limit_database_pages(&self, pages: u32) {
        self.inner.limit_database_pages(pages);
    }

    /// Rows without files: `(study, image)` numbers.
    pub(crate) fn insert_generated_rows(&self, images: impl Iterator<Item = (u32, u32)>) {
        self.inner
            .write(|tx| {
                let mut touched = store::Touched::default();
                for (study, image) in images {
                    let file = parse::Parsed {
                        patient_name: format!("Patient^Nummer{study}"),
                        patient_id: format!("ID{study}"),
                        study_uid: Some(format!("1.{study}")),
                        study_date: format!("2024{:02}{:02}", study % 12 + 1, study % 28 + 1),
                        series_uid: Some(format!("1.{study}.1")),
                        modality: "CT".into(),
                        sop_uid: format!("1.{study}.1.{image}"),
                        instance_number: Some(image as i32),
                        frames: 1,
                        rows: 512,
                        columns: 512,
                        plane: Some(viewer_types::PlaneGeometry {
                            origin: [0.0, 0.0, -f64::from(image)],
                            row_dir: [1.0, 0.0, 0.0],
                            col_dir: [0.0, 1.0, 0.0],
                            col_spacing: 1.0,
                            row_spacing: 1.0,
                        }),
                        ..Default::default()
                    };
                    let stored = store::Stored {
                        file: FileId(i64::from(image)),
                        path: None,
                        size: 1,
                        hash: None,
                        modified: None,
                    };
                    store::insert_image(tx, &file, &stored, now(), &mut touched)?;
                }
                store::regroup(tx, &touched)
            })
            .unwrap();
    }
}
