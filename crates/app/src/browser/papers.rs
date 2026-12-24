//! Notes and attached files of a study. They came from another program and are only read here.

use super::dialog::{Dialog, close};
use super::work::Done;
use super::{Browser, BrowserContext, words};
use crate::theme;
use eframe::egui::{self, Button, Frame, RichText, Ui};
use std::path::{Path, PathBuf};
use viewer_library::{Attachment, AttachmentId, Library, StudyId, StudyNote, StudyRow};

/// What the program of the system for this kind of file only shows. Everything else, for
/// example a program with the name of a report, can be saved but not opened.
const DOCUMENTS: [&str; 6] = ["rtf", "pdf", "doc", "docx", "odt", "txt"];

pub fn is_document(name: &str) -> bool {
    let ending = Path::new(name).extension().and_then(|e| e.to_str());
    ending.is_some_and(|e| DOCUMENTS.iter().any(|d| d.eq_ignore_ascii_case(e)))
}

/// Of one study.
#[derive(Clone, Default, PartialEq)]
pub struct Papers {
    pub notes: Vec<StudyNote>,
    pub attachments: Vec<Attachment>,
}

impl Papers {
    pub fn read(library: &Library, study: StudyId) -> viewer_library::Result<Self> {
        Ok(Self {
            notes: library.notes(study)?,
            attachments: library.attachments(study)?,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.attachments.is_empty()
    }

    /// "2 notes, 1 attachment"
    pub fn text(&self) -> String {
        let notes = words::count(self.notes.len() as u64, "note", "notes");
        let files = self.attachments.len() as u64;
        let files = words::count(files, "attachment", "attachments");
        match (self.notes.is_empty(), self.attachments.is_empty()) {
            (false, true) => notes,
            (true, _) => files,
            _ => format!("{notes}, {files}"),
        }
    }
}

pub struct PapersDialog {
    study: Box<StudyRow>,
    papers: Papers,
    focused: bool,
}

impl PapersDialog {
    pub fn ui(&mut self, ui: &mut Ui, list: &mut Browser, cx: &mut BrowserContext) -> bool {
        ui.heading("Notes and attachments");
        ui.label(words::study(&self.study));
        let (added, arrived) = (self.study.date_added, self.study.date_arrived);
        if added != arrived {
            let text = format!(
                "Added in the other program on {}, came into this library on {}",
                words::time(added),
                words::time(arrived)
            );
            ui.colored_label(theme::DIM, text);
        }
        ui.add_space(6.0);
        let height = (ui.ctx().content_rect().height() - 260.0).clamp(120.0, 420.0);
        egui::ScrollArea::vertical()
            .id_salt("papers")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for note in &self.papers.notes {
                    Frame::new()
                        .fill(theme::WELL)
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let title = RichText::new(&note.title).size(theme::SMALL);
                            ui.label(title.color(theme::DIM));
                            ui.label(&note.text);
                        });
                }
                for file in &self.papers.attachments {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(&file.name);
                        ui.colored_label(theme::DIM, words::size(file.size));
                        if is_document(&file.name) && ui.button("Open").clicked() {
                            list.open_attachment(file.id);
                        }
                        if ui.add(Button::new("Save a copy…")).clicked() {
                            list.ask_copy(file.id, &file.name, cx);
                        }
                    });
                }
            });
        if !self.papers.attachments.is_empty() {
            let text = "The files are shown as copies. Changes to them do not come back into the \
                        library.";
            ui.colored_label(theme::DIM, text);
        }
        ui.add_space(8.0);
        close(ui, &mut self.focused)
    }
}

impl Browser {
    /// Of the study whose series are shown.
    pub fn papers(&self) -> Option<&Papers> {
        let (study, papers) = self.papers.as_ref()?;
        let shown = self.selection.focus().is_some_and(|f| f.1 == *study);
        (shown && !papers.is_empty()).then_some(papers)
    }

    pub fn show_papers(&mut self) {
        let row = self.selection.focus().and_then(|(i, _)| self.row(i));
        if let (Some(row), Some(papers)) = (row.cloned(), self.papers().cloned())
            && self.papers.as_ref().is_some_and(|p| p.0 == row.id)
        {
            self.dialog = Some(Dialog::Papers(PapersDialog {
                study: Box::new(row),
                papers,
                focused: false,
            }));
        }
    }

    pub(super) fn open_attachment(&mut self, id: AttachmentId) {
        self.long(move |library| {
            let copy = library.copy_attachment(id).map_err(|e| e.to_string());
            Done::Paper(copy.and_then(|path| start_program(&path)).err())
        });
    }

    fn ask_copy(&mut self, id: AttachmentId, name: &str, cx: &BrowserContext) {
        // Made on this thread, as macOS demands, and awaited on another one.
        let dialog = rfd::AsyncFileDialog::new().set_file_name(name).save_file();
        // The library is used on the other thread, but no query waits for the user.
        let _ = cx;
        self.long(move |library| match pollster::block_on(dialog) {
            Some(file) => Done::Paper(copy_to(library, id, file.path()).err()),
            None => Done::Paper(None),
        });
    }
}

/// Not into the library: what is there belongs to it.
pub fn copy_to(library: &Library, id: AttachmentId, to: &Path) -> Result<(), String> {
    let folder = to.parent().and_then(|p| p.canonicalize().ok());
    let folder = folder.ok_or("The folder cannot be opened.")?;
    let own = library.root().canonicalize();
    if own.is_ok_and(|own| folder.starts_with(own)) {
        return Err("Choose a folder outside of the library.".into());
    }
    let from: PathBuf = library.copy_attachment(id).map_err(|e| e.to_string())?;
    let mut read = std::fs::File::open(from).map_err(|e| e.kind().to_string())?;
    let written = std::fs::File::create(to).and_then(|mut f| std::io::copy(&mut read, &mut f));
    written
        .map(drop)
        .map_err(|e| format!("The copy was not written: {}", e.kind()))
}

/// The program that the user has chosen for this kind of file.
#[cfg(windows)]
pub fn start_program(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let null = std::ptr::null();
    // SAFETY: the path ends with zero and lives until the call is over. The others may be null.
    let result = unsafe {
        let window = std::ptr::null_mut();
        ShellExecuteW(window, null, path.as_ptr(), null, null, SW_SHOWNORMAL)
    };
    // Up to 32 are errors, as Windows says.
    if result as usize > 32 {
        Ok(())
    } else {
        Err("No program for this kind of file could be started".into())
    }
}

#[cfg(not(windows))]
pub fn start_program(path: &Path) -> Result<(), String> {
    let mut open = std::process::Command::new("open");
    match open.arg(path).status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err("No program for this kind of file could be started".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_are_opened() {
        for name in ["a.rtf", "A.PDF", "x.y.docx", "report.txt"] {
            assert!(is_document(name), "{name}");
        }
        for name in [
            "a.exe",
            "a.rtf.exe",
            "rtf",
            "a.pages.zip",
            "a.docm",
            "a",
            ".rtf",
            "",
        ] {
            assert!(!is_document(name), "{name}");
        }
    }
}
