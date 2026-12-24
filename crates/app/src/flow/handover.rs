//! The program is started a second time with a file, while this one is minimised.

use super::{Stage, Step};
use crate::app::App;
use eframe::egui;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use viewer_library::StudyId;

#[derive(Default)]
pub struct SecondStart {
    child: Option<Child>,
    /// A copy, as a file of the library itself is not what somebody would open.
    file: PathBuf,
    study: Option<StudyId>,
}

impl Drop for SecondStart {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_file(&self.file);
    }
}

impl Step for SecondStart {
    fn name(&self) -> String {
        "second-start".into()
    }

    /// See the step that brings a window back.
    fn slow_by_nature(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &egui::Context) -> Result<(), String> {
        let last = app.browser.total().unwrap_or(0).saturating_sub(1);
        // The list is loaded in parts. In a long one the last study is not there.
        let row = app.browser.row(last).or_else(|| app.browser.row(0));
        let study = row.ok_or("the library is empty")?.id;
        let files = app.with_features(|_, cx| cx.services.library.study_files(study));
        let files = files.ok_or("the library is not open")?;
        let files = files.map_err(|e| e.to_string())?;
        let image = files.iter().find(|f| f.has_pixels).ok_or("no image")?;
        self.file =
            std::path::absolute(stage.dir.join("a second start.dcm")).map_err(|e| e.to_string())?;
        std::fs::copy(&image.path, &self.file).map_err(|e| format!("no copy: {}", e.kind()))?;
        self.study = Some(study);
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = Command::new(program)
            .arg("--library")
            .arg(app.folder())
            .arg(&self.file)
            .stdin(Stdio::null())
            .spawn();
        self.child = Some(child.map_err(|e| format!("no second start: {e}"))?);
        Ok(())
    }

    fn done(
        &mut self,
        stage: &mut Stage,
        app: &mut App,
        ctx: &egui::Context,
    ) -> Result<bool, String> {
        if let Some(child) = &mut self.child {
            let Some(status) = child.try_wait().map_err(|e| e.to_string())? else {
                return Ok(false);
            };
            self.child = None;
            if !status.success() {
                return Err(format!("the second start ended with {status}"));
            }
            stage.note = Some(format!(
                "handed over after {:.2} s",
                stage.began.elapsed().as_secs_f64()
            ));
        }
        if app.is_opening() {
            return Ok(false);
        }
        let Some(view) = self.study.and_then(|s| app.view_of(s)) else {
            return Ok(false);
        };
        if let Some(before) = stage.view.replace(view).filter(|v| *v != view) {
            app.close_view(before);
        }
        let there = ctx.input(|i| i.viewport().minimized) != Some(true);
        Ok(there && stage.settled(app))
    }
}
