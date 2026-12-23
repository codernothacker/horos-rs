use std::path::{Path, PathBuf};
use std::sync::Arc;

use viewer_types::FrameRef;

use crate::*;

/// An open study library: a folder with a database and image files.
#[derive(Clone)]
pub struct Library {
    inner: Arc<Inner>,
}

struct Inner {}

impl Library {
    /// Open the library in this folder, or create it.
    ///
    /// The folder has to be on a local disk. Work that a crash has cut short
    /// is cleaned up here. Fails with [`Error::InUse`] while another process
    /// has the library open.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let _ = root;
        todo!()
    }

    pub fn root(&self) -> &Path {
        todo!()
    }

    /// Files put here are imported by [`Self::watch_incoming`]. The network
    /// receiver should store here too, so that nothing is lost in a crash.
    pub fn incoming_dir(&self) -> PathBuf {
        todo!()
    }

    // Import

    /// Import files and folders with everything inside them.
    pub fn import(&self, sources: Vec<PathBuf>, options: ImportOptions) -> Result<ImportJob> {
        let _ = (sources, options);
        todo!()
    }

    /// Import what appears in [`Self::incoming_dir`] until cancelled. Each
    /// file is deleted once its copy is safely recorded; files that cannot
    /// be read go to the quarantine folder. The watch ends when the disk is
    /// full, leaving all files where they are.
    pub fn watch_incoming(&self, options: WatchOptions) -> Result<ImportJob> {
        let _ = options;
        todo!()
    }

    /// Import one complete file received from the network. The library takes
    /// it over: it is deleted once its copy is safely recorded, or moved to
    /// the quarantine folder. On an error it is still where it was.
    pub fn import_received(&self, path: &Path) -> Result<Received> {
        let _ = path;
        todo!()
    }

    pub fn quarantined(&self) -> Result<Vec<QuarantineEntry>> {
        todo!()
    }

    pub fn delete_quarantined(&self, id: QuarantineId) -> Result<()> {
        let _ = id;
        todo!()
    }

    // Queries

    pub fn studies(&self, query: &StudyQuery) -> Result<StudyPage> {
        let _ = query;
        todo!()
    }

    /// `None` when it does not exist.
    pub fn study(&self, study: StudyId) -> Result<Option<StudyRow>> {
        let _ = study;
        todo!()
    }

    /// Modalities in the library, sorted, for a filter menu.
    pub fn modalities(&self) -> Result<Vec<String>> {
        todo!()
    }

    /// Display series by series number.
    pub fn series(&self, study: StudyId) -> Result<Vec<SeriesRow>> {
        let _ = study;
        todo!()
    }

    /// Frames in display order: by position along the slice normal when every
    /// frame has a different one, else by instance number. Reports and other
    /// objects without pixels are left out.
    pub fn frames(&self, series: SeriesId) -> Result<Vec<FrameRef>> {
        let _ = series;
        todo!()
    }

    /// As [`Self::frames`], with what is needed to flag key images.
    pub fn frame_entries(&self, series: SeriesId) -> Result<Vec<FrameEntry>> {
        let _ = series;
        todo!()
    }

    /// Key images of a study, by series and display order.
    pub fn key_images(&self, study: StudyId) -> Result<Vec<FrameEntry>> {
        let _ = study;
        todo!()
    }

    // Changes

    /// Remember that the study was opened now.
    pub fn mark_opened(&self, study: StudyId) -> Result<()> {
        let _ = study;
        todo!()
    }

    pub fn set_status(&self, study: StudyId, status: StudyStatus) -> Result<()> {
        let _ = (study, status);
        todo!()
    }

    pub fn set_study_comment(&self, study: StudyId, comment: &str) -> Result<()> {
        let _ = (study, comment);
        todo!()
    }

    pub fn set_series_comment(&self, series: SeriesId, comment: &str) -> Result<()> {
        let _ = (series, comment);
        todo!()
    }

    /// Locked studies cannot be deleted.
    pub fn set_locked(&self, study: StudyId, locked: bool) -> Result<()> {
        let _ = (study, locked);
        todo!()
    }

    pub fn set_key_image(&self, image: ImageId, frame: u32, key: bool) -> Result<()> {
        let _ = (image, frame, key);
        todo!()
    }

    // Albums

    /// Albums in the order they were made, with the number of studies.
    pub fn albums(&self) -> Result<Vec<Album>> {
        todo!()
    }

    pub fn create_album(&self, name: &str) -> Result<AlbumId> {
        let _ = name;
        todo!()
    }

    pub fn create_smart_album(&self, name: &str, filter: &StudyFilter) -> Result<AlbumId> {
        let _ = (name, filter);
        todo!()
    }

    pub fn rename_album(&self, album: AlbumId, name: &str) -> Result<()> {
        let _ = (album, name);
        todo!()
    }

    pub fn set_album_filter(&self, album: AlbumId, filter: &StudyFilter) -> Result<()> {
        let _ = (album, filter);
        todo!()
    }

    /// Deletes the album, not its studies.
    pub fn delete_album(&self, album: AlbumId) -> Result<()> {
        let _ = album;
        todo!()
    }

    pub fn add_to_album(&self, album: AlbumId, studies: &[StudyId]) -> Result<()> {
        let _ = (album, studies);
        todo!()
    }

    pub fn remove_from_album(&self, album: AlbumId, studies: &[StudyId]) -> Result<()> {
        let _ = (album, studies);
        todo!()
    }

    // Deletion

    /// Delete studies and the copies the library made. Files indexed in place
    /// stay on disk. If any study is locked, nothing is deleted.
    pub fn delete_studies(&self, studies: &[StudyId]) -> Result<DeleteReport> {
        let _ = studies;
        todo!()
    }

    /// As [`Self::delete_studies`]. A study without series left is deleted.
    pub fn delete_series(&self, series: &[SeriesId]) -> Result<DeleteReport> {
        let _ = series;
        todo!()
    }

    /// Studies that the policy allows to delete, longest unused first.
    /// Deletes nothing.
    pub fn propose_autoclean(&self, policy: &AutocleanPolicy) -> Result<Vec<CleanCandidate>> {
        let _ = policy;
        todo!()
    }

    /// Delete the given studies, except those that are now locked or in a
    /// manual album.
    pub fn apply_autoclean(&self, studies: &[StudyId]) -> Result<CleanReport> {
        let _ = studies;
        todo!()
    }

    // Thumbnails

    /// Small picture of a frame at its default window, at most
    /// [`Self::THUMBNAIL_SIZE`] pixels wide and high. Kept on disk; the first
    /// call decodes the frame, so call it from a background thread.
    pub fn thumbnail(&self, image: ImageId, frame: u32) -> Result<Thumbnail> {
        let _ = (image, frame);
        todo!()
    }

    pub const THUMBNAIL_SIZE: u32 = 160;
}
