//! The page for the film printers, which the settings lead to. The same choices as beside the
//! pages of a print.

use super::dicom;
use super::editor::{CertificateFile, Editor, Wish};
use super::page::Step;
use super::{Answer, PRINTERS};
use crate::feature::{FeatureContext, Request};
use crate::pacs::widgets::{self, button, hint, main_button, title};
use crate::tasks::Post;
use crate::theme;
use eframe::egui::{self, Button, Frame, Margin, ScrollArea, Ui, vec2};
use viewer_dicom_print::about;
use viewer_engine::CancelToken;

#[derive(Default)]
pub struct Printers {
    pub editor: Option<Editor>,
    checks: u32,
    pub wants_certificate: Option<CertificateFile>,
}

impl Printers {
    pub fn settled(&self) -> bool {
        self.editor.as_ref().is_none_or(|e| e.checking.is_none())
    }

    pub fn receive(&mut self, step: Step) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        match step {
            Step::Asked(number, answer) if editor.checks == number => {
                (editor.checking, editor.checked) = (None, Some(answer));
            }
            Step::Certificate(file, path) => editor.picked(file, path),
            _ => {}
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, post: Option<&Post<Answer>>, cx: &mut FeatureContext) {
        widgets::page(ui, cx.own_window, |ui| {
            let part = Frame::new().inner_margin(14);
            egui::Panel::left("film-printers")
                .frame(theme::well().inner_margin(8))
                .exact_size(300.0)
                .resizable(false)
                .show(ui, |ui| self.list(ui, cx));
            part.show(ui, |ui| {
                ui.set_max_width(420.0);
                if self.editor.is_none() {
                    hint(ui, "Choose a printer, or make a new one.");
                    return;
                }
                egui::Panel::bottom("film-printer-go")
                    .frame(Frame::new().inner_margin(Margin::symmetric(0, 8)))
                    .show_separator_line(false)
                    .show(ui, |ui| self.go(ui, post, cx));
                ScrollArea::vertical()
                    .id_salt("film-printer")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(editor) = &mut self.editor
                            && let Wish::Pick(file) = editor.ui(ui)
                        {
                            self.wants_certificate = Some(file);
                            ui.ctx().request_repaint();
                        }
                    });
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, cx: &FeatureContext) {
        ui.horizontal(|ui| {
            title(ui, "Film printers");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if button(ui, "New", true).clicked() {
                    self.checks += 1;
                    self.editor = Some(Editor::new(None, self.checks));
                }
            });
        });
        let all = &cx.settings.print.dicom_printers;
        if all.is_empty() {
            hint(ui, "There is no DICOM printer yet.");
        }
        for printer in all {
            let now = self.editor.as_ref().and_then(|e| e.old.as_ref());
            let row = Button::selectable(now == Some(&printer.name), printer.name.as_str())
                .truncate()
                .min_size(vec2(ui.available_width(), theme::CONTROL));
            if ui.add(row).clicked() {
                self.checks += 1;
                self.editor = Some(Editor::new(Some(printer), self.checks));
            }
            let place = format!("{}, {}:{}", printer.ae_title, printer.host, printer.port);
            ui.indent("place", |ui| hint(ui, &place));
        }
    }

    fn go(&mut self, ui: &mut Ui, post: Option<&Post<Answer>>, cx: &mut FeatureContext) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let all = &mut cx.settings.print.dicom_printers;
        if editor.removes {
            if editor.removes_ui(ui) {
                all.retain(|p| Some(&p.name) != editor.old.as_ref());
                if cx.settings.print.dicom == editor.old {
                    cx.settings.print.dicom = None;
                }
                self.editor = None;
                cx.services.ask(Request::SaveSettings);
            }
            return;
        }
        if let Some(why) = &editor.wrong {
            ui.colored_label(theme::ERROR, why);
        }
        let (free, old) = (editor.checking.is_none(), editor.old.is_some());
        let (mut save, mut check, mut cancel) = (false, false, false);
        ui.horizontal_wrapped(|ui| {
            save = main_button(ui, "Save", true).clicked();
            cancel = button(ui, "Cancel", true).clicked();
            check = button(ui, "Check connection", free).clicked();
            editor.removes = old && button(ui, "Remove…", true).clicked();
        });
        if cancel {
            self.editor = None;
            return;
        }
        if !save && !check {
            return;
        }
        let printer = match editor.read(all) {
            Ok(printer) => printer,
            Err(e) => {
                editor.wrong = Some(e);
                return;
            }
        };
        if save {
            let old = editor.old.take();
            // The one that is used stays so under its new name.
            if old.is_some() && cx.settings.print.dicom == old {
                cx.settings.print.dicom = Some(printer.name.clone());
            }
            match all.iter_mut().find(|p| Some(&p.name) == old.as_ref()) {
                Some(place) => *place = printer,
                None => all.push(printer),
            }
            self.editor = None;
            cx.services.ask(Request::SaveSettings);
            return;
        }
        let Some(post) = post.cloned() else {
            return;
        };
        let stop = CancelToken::default();
        self.checks += 1;
        let number = self.checks;
        (editor.wrong, editor.checked) = (None, None);
        (editor.checks, editor.checking) = (number, Some(stop.clone()));
        let asked = cx.services.tasks.detached("print-check-printer", move |_| {
            let answer = about(&printer, dicom::stop(&stop)).map_err(|e| e.to_string());
            post.send(Answer(PRINTERS, Step::Asked(number, answer)));
        });
        if let Err(e) = asked {
            (editor.checking, editor.wrong) = (None, Some(e));
        }
    }
}
