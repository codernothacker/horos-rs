//! What the counts and issues mean, in words.

use super::work::Stopped;
use crate::theme;
use eframe::egui::Color32;
use std::path::Path;
use viewer_library::StopReason;
use viewer_migrate::{
    AlbumOutcome, AlbumPlan, FileTally, IssueKind, NotExact, NotTaken, Phase, Report, RoiTally,
    Strays, Tally, UseSign,
};

/// Without what Windows writes before the full path of a folder for programs.
pub fn place(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(short) => match short.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => short.to_owned(),
        },
        None => text,
    }
}

pub type Number = (&'static str, u64);

fn without_zeros<const N: usize>(all: [Number; N]) -> Vec<Number> {
    all.into_iter().filter(|(_, n)| *n > 0).collect()
}

/// The first one always, the others when there are any.
pub fn files(f: &FileTally) -> Vec<Number> {
    let mut out = vec![("Files in the database", f.found)];
    out.extend(without_zeros([
        ("New in the library", f.imported),
        ("In the library already", f.duplicates),
        ("Put back, the library had lost them", f.restored),
        (
            "Need a decision, the library has another image with the same ID",
            f.conflicts,
        ),
        ("Missing in the Horos folder", f.missing),
        ("Outside of the Horos folder, not touched", f.outside),
        ("Without a usable name in the database", f.no_path),
        ("Cannot be read", f.unreadable),
        ("Damaged or not DICOM", f.failed),
        ("Not done", f.not_done),
    ]));
    out
}

pub fn rois(r: &RoiTally) -> Vec<Number> {
    let mut all = without_zeros([
        ("ROIs", r.found),
        ("ROIs on their images here", r.usable),
        (
            "ROIs shown on one image here, on the whole series in Horos",
            r.on_whole_series,
        ),
    ]);
    all.extend(lost_rois(r));
    all
}

/// Those that nobody would see here.
pub fn lost_rois(r: &RoiTally) -> Vec<Number> {
    without_zeros([
        (
            "ROIs of kinds that this program does not have",
            r.other_kind,
        ),
        ("ROIs whose image is missing", r.without_image),
        ("ROIs that cannot be read", r.unreadable),
        (
            "ROIs changed in Horos since an earlier import",
            r.changed_in_horos,
        ),
    ])
}

pub fn strays(s: &Strays) -> Vec<Number> {
    without_zeros([
        ("Files that the database does not name", s.images),
        (
            "Files that Horos had received but not yet taken in",
            s.waiting,
        ),
        ("Files that Horos could not read", s.refused),
        ("Report files that belong to no study", s.reports),
        ("Files with ROIs of a very old version", s.old_rois),
    ])
}

pub fn not_taken(what: NotTaken) -> &'static str {
    match what {
        NotTaken::ImageComments => "Comments on single images",
        NotTaken::SeriesStates => "States of series and images",
        NotTaken::ViewSettings => "Window, zoom and rotation of series",
        NotTaken::WindowStates => "Arrangements of windows",
        NotTaken::Dictations => "Links to dictations",
        NotTaken::ThreeDStates => "Saved 3D views",
        NotTaken::Templates => "Templates for reports and web pages",
        NotTaken::LogEntries => "Entries of the network log",
        _ => "Other things",
    }
}

/// All kinds of which Horos had something.
pub fn tallies(r: &Report) -> Vec<(&'static str, &Tally)> {
    let all = [
        ("Studies", &r.studies),
        ("Comments on studies", &r.study_comments),
        ("Comments on series", &r.series_comments),
        ("Further comments, as notes", &r.more_comments),
        ("Dates added", &r.dates_added),
        ("Dates opened", &r.dates_opened),
        ("States", &r.statuses),
        ("Locks", &r.locks),
        ("Key images", &r.key_images),
        ("Files with ROIs", &r.roi_files),
        ("Reports, as attachments", &r.reports),
    ];
    all.into_iter().filter(|(_, t)| t.found > 0).collect()
}

pub fn parts(t: &Tally) -> Vec<Number> {
    without_zeros([
        ("new", t.taken),
        ("here already", t.present),
        ("kept as it is here", t.kept),
        ("belongs to nothing here", t.without_target),
        ("not possible", t.failed),
        ("not done", t.not_done),
    ])
}

pub fn plan(plan: AlbumPlan) -> (String, Color32) {
    match plan {
        AlbumPlan::Album => ("Album".into(), theme::TEXT),
        AlbumPlan::Smart => ("Smart album with the same rule".into(), theme::TEXT),
        AlbumPlan::Snapshot(why) => (
            format!(
                "Album with the studies it shows now, because {}",
                reason(why)
            ),
            theme::WARN,
        ),
        AlbumPlan::OnlyRule(why) => (only_rule(why), theme::WARN),
    }
}

fn only_rule(why: NotExact) -> String {
    format!("No album, only its rule is kept: {}", reason(why))
}

fn reason(why: NotExact) -> String {
    why.to_string()
}

pub fn outcome(outcome: &AlbumOutcome) -> String {
    match outcome {
        AlbumOutcome::Album(_) => "Album.".into(),
        AlbumOutcome::Smart(_) => "Smart album with the same rule.".into(),
        AlbumOutcome::Snapshot(_, why) => {
            let why = reason(*why);
            format!("Album with the studies it showed at the import, because {why}.")
        }
        AlbumOutcome::OnlyRule(why) => format!("{}.", only_rule(*why)),
        AlbumOutcome::Deleted => "You have deleted it since an earlier import.".into(),
        AlbumOutcome::NotDone => "Not done.".into(),
    }
}

pub fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Finding => "Looking for the files",
        Phase::Files => "Copying images",
        Phase::Annotations => "Comments, states and key images",
        Phase::Albums => "Albums",
        Phase::Rois => "Checking the ROIs",
        Phase::Reports => "Reports",
    }
}

pub fn sign(sign: UseSign) -> &'static str {
    match sign {
        UseSign::OpenJournal => "Beside the database is a file for unfinished changes.",
        UseSign::Loading => "Horos has marked the database as being loaded.",
        UseSign::Locked => "Another program has the database open.",
    }
}

pub fn issue(kind: &IssueKind, count: u64) -> String {
    let text = match kind {
        IssueKind::DatabaseDamaged => "The database is damaged; what can be read is taken over",
        IssueKind::FieldDamaged => "Damaged values in the database",
        IssueKind::WithoutParent => "Entries of the database that belong to nothing",
        IssueKind::DataElsewhere => "The images are in another folder",
        IssueKind::FileMissing => "Missing file",
        IssueKind::FileOutside => "File outside of the Horos folder",
        IssueKind::NoPath => "Image without a usable file name",
        IssueKind::FileUnreadable(why) => return format!("File cannot be read ({why})"),
        IssueKind::FileFailed(why) => return format!("File not imported: {why}"),
        IssueKind::StudyComment => "The study has another comment here; in Horos it is",
        IssueKind::SeriesComment => "The series has another comment here; in Horos it is",
        IssueKind::Status => "The study has another state here; in Horos it is number",
        IssueKind::BadStatus => "Unknown state",
        IssueKind::BadDate => "A date is damaged or in the future",
        IssueKind::KeyFrame => "Key image that the file does not have",
        IssueKind::RoiFile(why) => return format!("ROIs cannot be read: {why}"),
        IssueKind::Roi(why) => return format!("ROIs: {why}"),
        IssueKind::RoiWithoutImage => "ROIs whose image is missing",
        IssueKind::RoisChanged => {
            "ROIs changed in Horos since an earlier import. Those that are here stay in use. \
             Choose under \"Files that need a decision\""
        }
        IssueKind::ReportIsLink => "The report is a web address, not a file",
        IssueKind::ReportMissing => "The file of a report is missing",
        IssueKind::ReportOutside => "The report is outside of the Horos folder",
        IssueKind::ReportFailed(why) => return format!("The report cannot be read ({why})"),
        _ => "Something else",
    };
    match count {
        0 | 1 => text.into(),
        n => format!("{text} ({n})"),
    }
}

/// Whether everything has arrived, in one sentence, and the colour for it.
pub fn state(r: &Report) -> (String, Color32) {
    let again = "Take the same folder over again to do the rest. Nothing will be there twice.";
    let all = || {
        let f = &r.files;
        let lost = f.missing + f.outside + f.no_path + f.unreadable + f.failed + f.conflicts;
        let complete = |t: &Tally| t.kept + t.without_target + t.failed + t.not_done == 0;
        lost == 0
            && tallies(r).iter().all(|(_, t)| complete(t))
            && r.albums.iter().all(|a| complete(&a.studies))
            && r.rois.usable == r.rois.found
    };
    match &r.stopped {
        _ if !r.adds_up() => {
            let text = "The counts do not add up. This is a mistake of this program: do not \
                        rely on the result.";
            (text.into(), theme::ERROR)
        }
        Some(StopReason::Cancelled) => (format!("Stopped before the end. {again}"), theme::WARN),
        Some(StopReason::DiskFull) => {
            let text = "Stopped, because the disk of the library is full. Make room.";
            (format!("{text} {again}"), theme::ERROR)
        }
        Some(StopReason::Failed(why)) => {
            (format!("Stopped by an error: {why}. {again}"), theme::ERROR)
        }
        None if all() => ("Everything was taken over.".into(), theme::ACCENT),
        None => {
            let text = "Taken over, but not all of it. What is missing or different is listed \
                        below.";
            (text.into(), theme::WARN)
        }
    }
}

pub fn stopped(why: Stopped) -> Option<String> {
    match why {
        Stopped::Failed(why) => Some(why),
        Stopped::Cancelled | Stopped::InUse(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_read_as_people_write_them() {
        for (path, text) in [
            (r"\\?\D:\Mac\Horos Data", r"D:\Mac\Horos Data"),
            (r"\\?\UNC\nas\x\Horos Data", r"\\nas\x\Horos Data"),
            ("/Volumes/Mac", "/Volumes/Mac"),
        ] {
            assert_eq!(place(Path::new(path)), text);
        }
    }
}
