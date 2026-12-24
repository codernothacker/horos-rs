//! ROIs that Horos 4.0.1 drew and measured, on this computer only. Nothing of it is in the
//! repository. Set `VIEWER_HOROS_SESSION` to its folder and `VIEWER_CORPUS` to that of the
//! images. With `--nocapture` the values of both programs are printed side by side.

use super::tests::{rois, settle};
use crate::testing::{Program, app, until, view, with_data};
use crate::viewer::StudyView;
use serde_json::Value;
use std::path::{Path, PathBuf};
use viewer_engine::Command;
use viewer_library::StudyId;

/// Name of the notes, the images, and the structured reports.
pub const TASKS: [(&str, &str, &str); 3] = [
    ("ct", "pydicom/CT_small.dcm", "ct_"),
    ("color", "synth/color/rgb_planar1.dcm", "color_"),
    ("oblique", "synth/geometry/mr_double_oblique_24", "oblique_"),
];

#[test]
fn rois_of_horos_are_shown_and_the_others_named() {
    let folder = |name| std::env::var_os(name).map(PathBuf::from);
    let (Some(session), Some(corpus)) = (folder("VIEWER_HOROS_SESSION"), folder("VIEWER_CORPUS"))
    else {
        println!("SKIPPED: VIEWER_HOROS_SESSION or VIEWER_CORPUS is not set");
        return;
    };
    for (task, images, reports) in TASKS {
        let temp = tempfile::tempdir().unwrap();
        let mut p = with_data(temp.path(), 1, |data| {
            std::fs::create_dir_all(data)?;
            let images = corpus.join("data").join(images);
            let mut files = Vec::new();
            if images.is_dir() {
                files.extend(std::fs::read_dir(images)?.flatten().map(|e| e.path()));
            } else {
                files.push(images);
            }
            let made = std::fs::read_dir(session.join("roi"))?.flatten();
            files.extend(made.map(|e| e.path()).filter(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                name.starts_with(reports) && name.ends_with("_sr.dcm")
            }));
            for (i, file) in files.iter().enumerate() {
                std::fs::copy(file, data.join(format!("{i}.dcm")))?;
            }
            Ok(files.len())
        });
        let study = app(&mut p).browser.row(0).unwrap().id;
        compare(&mut p, study, &session, task);
    }
}

/// Every ROI that Horos showed in the study of a task against what is shown here. Returns how
/// many there are.
pub fn compare(p: &mut Program, study: StudyId, session: &Path, task: &str) -> usize {
    app(p).open(study, None);
    until(p, "study", |a| view(a).is_some_and(StudyView::settled));

    let notes = session.join(format!("notes/A_{task}.json"));
    let notes: Value = serde_json::from_slice(&std::fs::read(notes).unwrap()).unwrap();
    let noted = notes["rois"].as_array().unwrap();
    let mut shown = Vec::new();
    let count = view(app(p))
        .unwrap()
        .active()
        .unwrap()
        .viewport
        .frame_count();
    for i in 0..count {
        let id = view(app(p)).unwrap().id;
        app(p).view_mut(id).unwrap().apply(Command::GoTo(i));
        settle(p);
        shown.extend(rois(p).labels.iter().map(|l| l.lines.clone()));
    }
    let told = rois(p).notes().to_vec();
    println!("\n{task}: {} noted, {} shown", noted.len(), shown.len());
    let kinds = ["layer", "axis", "tagt"];
    let mut missing = 0;
    for roi in noted {
        let (id, name) = (roi["id"].as_str().unwrap(), roi["name"].as_str().unwrap());
        let text = roi["text_on_screen"].as_array().unwrap().iter();
        let text: Vec<_> = text.filter_map(Value::as_str).skip(1).collect();
        let ours = shown
            .iter()
            .find(|l| l[0] == name)
            .map(|l| l[1..].join("; "));
        let is_other = kinds.iter().any(|k| id.contains(k));
        missing += usize::from(is_other);
        assert_eq!(ours.is_none(), is_other, "{id}");
        let ours = ours.unwrap_or("not shown, named in the notice".into());
        println!("{id} | {} | {ours}", text.join("; "));
    }
    assert_eq!(shown.len() + missing, noted.len());
    for note in &told {
        println!("notice: {note}");
    }
    let kinds = ["Layer", "Axis", "TAGT"].iter();
    let named = kinds
        .filter(|k| told.iter().any(|t| t.contains(**k)))
        .count();
    assert_eq!(named, missing, "{told:?}");
    // Looking at them is no change.
    assert!(!rois(p).is_unsaved());
    noted.len()
}
