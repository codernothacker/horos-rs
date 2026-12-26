//! From a series in the library to volumes in main memory.

use super::measure;
use crate::tasks::{Post, Services};
use std::sync::Arc;
use viewer_engine::{DicomSource, FrameSource};
use viewer_library::{FilesHeld, Library, SeriesId, SeriesRow, StudyRow};
use viewer_mpr::{
    BuildError, BuildOptions, Frames, Job, SeriesFrames, SeriesVolume, Split, TimeError, TimePlan,
    build_volume,
};
use viewer_types::FrameRef;

/// What the library knows about a series.
pub struct Found {
    pub frames: Vec<FrameRef>,
    /// Missing when the files do not say to which study they belong.
    pub study: Option<Study>,
    /// Until all of the frames are read.
    held: Option<FilesHeld>,
    /// The series that the library made of the phases of one DICOM series, in their order.
    /// Empty when this is not one of them.
    pub phases: Vec<Vec<FrameRef>>,
    /// Of the study, when that is known.
    pub measures: Option<Arc<measure::Store>>,
}

#[derive(Clone)]
pub struct Study {
    pub row: StudyRow,
    pub series: Vec<SeriesRow>,
}

impl Study {
    pub fn series(&self, id: SeriesId) -> Option<&SeriesRow> {
        self.series.iter().find(|s| s.id == id)
    }
}

pub type Answer = (u32, u64, Result<Box<Found>, String>);

/// Asks on another thread, as the library and the first file may be slow. `tab` and `request`
/// come back with the answer.
pub fn find(services: Services, series: SeriesId, tab: u32, request: u64, post: Post<Answer>) {
    let library = services.library.clone();
    let answer = post.clone();
    let started = services.tasks.detached("mpr-find", move |_| {
        let found = look_up(&library, series).map_err(|e| e.to_string());
        answer.send((tab, request, found.map(Box::new)));
    });
    if let Err(e) = started {
        post.send((tab, request, Err(e)));
    }
}

fn look_up(library: &Library, id: SeriesId) -> Result<Found, viewer_library::Error> {
    let held = library.hold_files();
    let frames = library.frames(id)?;
    let mut found = Found {
        held: Some(held),
        study: None,
        phases: Vec::new(),
        measures: None,
        frames,
    };
    let first = found.frames.first();
    let header = first.and_then(|f| DicomSource::default().header(f).ok());
    let Some(uid) = header.and_then(|h| h.file.study_uid.clone()) else {
        return Ok(found);
    };
    for row in library.studies_by_study_instance_uid(&uid)? {
        let series = library.series(row.id)?;
        // Of merged studies the one that the series belongs to, as it can be of another patient.
        if series.iter().any(|s| s.id == id && s.merged_from.is_none()) {
            let measures = library.space_measures(row.id)?;
            found.measures = Some(Arc::new(measure::Store::new(measures)));
            found.study = Some(Study { row, series });
            break;
        }
    }
    let Some(study) = &found.study else {
        return Ok(found);
    };
    let phases = phases_with(&study.series, id);
    if phases.len() > 1 {
        let frames = phases.into_iter().map(|p| library.frames(p));
        found.phases = frames.collect::<Result<_, _>>()?;
    }
    Ok(found)
}

/// The library puts each cardiac phase of a DICOM series into a series of its own and labels
/// it. The label is only a hint: whether these are phases is decided from their headers.
pub(crate) fn phases_with(series: &[SeriesRow], id: SeriesId) -> Vec<SeriesId> {
    let is_phase = |s: &&SeriesRow| s.split_label.starts_with("Phase ");
    let Some(this) = series.iter().find(|s| s.id == id).filter(is_phase) else {
        return Vec::new();
    };
    let rest = |s: &SeriesRow| {
        let label = s.split_label.split_once(", ");
        label.map(|l| l.1.to_owned())
    };
    let mut phases: Vec<&SeriesRow> = series
        .iter()
        .filter(is_phase)
        .filter(|s| {
            s.series_instance_uids == this.series_instance_uids
                && s.series_number == this.series_number
                && rest(s) == rest(this)
        })
        .collect();
    // Two digits each.
    phases.sort_by(|a, b| a.split_label.cmp(&b.split_label));
    phases.iter().map(|s| s.id).collect()
}

/// What became of a series.
pub enum Opened {
    /// With the reason when it is one phase, but could not be shown with the others.
    Volume(Box<SeriesVolume>, Option<String>),
    Time(Box<TimePlan>),
    /// Several stacks that differ in something that is not time, such as echoes. The user
    /// picks one.
    Stacks(Box<Split>, Arc<dyn Frames>),
    /// In the words of `viewer-mpr`.
    Refused(String),
}

pub type Loading = Job<Opened>;

/// Reads a series, or the phases it belongs to.
pub fn load(
    services: Services,
    found: &mut Found,
    options: BuildOptions,
    wake: impl Fn() + Send + 'static,
) -> Loading {
    let open = |frames: Vec<FrameRef>| -> Arc<dyn Frames> {
        Arc::new(SeriesFrames::new(services.loader.open(frames)))
    };
    let held = found.held.take();
    let whole = open(std::mem::take(&mut found.frames));
    let phases: Vec<Arc<dyn Frames>> = found.phases.drain(..).map(open).collect();
    Job::spawn(
        move |cancel, progress| {
            let _held = held;
            let mut alone = None;
            if !phases.is_empty() {
                match TimePlan::from_split(phases, options.clone(), cancel, progress) {
                    Ok(plan) => return Ok(Opened::Time(Box::new(plan))),
                    Err(TimeError::Series(BuildError::Cancelled)) => {
                        return Err(BuildError::Cancelled);
                    }
                    // Then this phase alone, as the library shows it.
                    Err(e) => alone = Some(format!("Shown without the other phases: {e}")),
                }
            }
            match build_volume(&*whole, &options, cancel, progress) {
                Ok(volume) => Ok(Opened::Volume(Box::new(volume), alone)),
                Err(BuildError::RepeatedPosition { .. }) => {
                    let plan = TimePlan::from_repeated(whole.clone(), options, cancel, progress);
                    Ok(match plan {
                        Ok(plan) => Opened::Time(Box::new(plan)),
                        Err(TimeError::NotTime(split)) => Opened::Stacks(split, whole),
                        Err(TimeError::Series(e)) => return Err(e),
                        Err(e) => Opened::Refused(e.to_string()),
                    })
                }
                Err(e) => Err(e),
            }
        },
        wake,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_library::StudyId;

    #[test]
    fn only_phases_of_the_same_series_belong_together() {
        let row = |id, uid: &str, label: &str| SeriesRow {
            id: SeriesId(id),
            study: StudyId(1),
            merged_from: None,
            series_instance_uids: vec![uid.into()],
            split_label: label.into(),
            series_number: Some(3),
            modality: "CT".into(),
            description: String::new(),
            protocol: String::new(),
            date: String::new(),
            time: String::new(),
            comment: String::new(),
            image_count: 1,
            frame_count: 1,
            key_image_count: 0,
            representative: None,
        };
        let series = [
            row(1, "1.2", "Phase 10"),
            row(2, "1.2", "Phase 05"),
            row(3, "1.3", "Phase 15"),
            row(4, "1.2", "TE 30"),
            row(5, "1.2", "Phase 15, TE 30"),
        ];
        let ids = |id| phases_with(&series, SeriesId(id));
        assert_eq!(ids(1), [SeriesId(2), SeriesId(1)]);
        assert_eq!(ids(5), [SeriesId(5)]);
        assert!(ids(4).is_empty() && ids(9).is_empty());
    }
}
