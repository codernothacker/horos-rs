//! The settings of a DICOM printer, in the column beside the pages.

use crate::pacs::widgets::{Answered, button, field, hint, named, question, title, warn};
use crate::theme;
use eframe::egui::{ComboBox, DragValue, Ui};
use std::path::PathBuf;
use viewer_dicom_print::{
    About, Color, Destination, FilmSize, Identity, Magnification, Medium, Printer, Priority, Tls,
};
use viewer_engine::CancelToken;

/// A file that belongs to a secure connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CertificateFile {
    Roots,
    Certificate,
    Key,
}

/// What the user wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    Nothing,
    Pick(CertificateFile),
}

#[derive(Default)]
struct TlsForm {
    on: bool,
    roots: String,
    certificate: String,
    key: String,
    server_name: String,
}

pub struct Editor {
    pub printer: Printer,
    /// Its name until now, when it is not a new one.
    pub old: Option<String>,
    tls: TlsForm,
    more: bool,
    pub removes: bool,
    pub wrong: Option<String>,
    /// The printer is being asked.
    pub checking: Option<CancelToken>,
    pub checked: Option<Result<About, String>>,
    /// Of the questions to a printer, only the last one counts.
    pub checks: u32,
}

fn shown(path: Option<&PathBuf>) -> String {
    path.map_or_else(String::new, |p| p.to_string_lossy().into_owned())
}

fn path(text: &str) -> Option<PathBuf> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.into())
}

impl Editor {
    pub fn new(printer: Option<&Printer>, checks: u32) -> Self {
        let tls = printer.and_then(|p| p.tls.as_ref());
        let identity = tls.and_then(|t| t.identity.as_ref());
        Self {
            old: printer.map(|p| p.name.clone()),
            tls: TlsForm {
                on: tls.is_some(),
                roots: shown(tls.and_then(|t| t.roots.as_ref())),
                certificate: shown(identity.map(|i| &i.certificate)),
                key: shown(identity.map(|i| &i.key)),
                server_name: tls.and_then(|t| t.server_name.clone()).unwrap_or_default(),
            },
            printer: printer.cloned().unwrap_or_default(),
            more: false,
            removes: false,
            wrong: None,
            checking: None,
            checked: None,
            checks,
        }
    }

    /// What is typed, or what is wrong with it. `others` are the names that are taken.
    pub fn read(&self, others: &[Printer]) -> Result<Printer, String> {
        let mut printer = self.printer.clone();
        for text in [
            &mut printer.name,
            &mut printer.host,
            &mut printer.ae_title,
            &mut printer.our_ae_title,
            &mut printer.configuration,
        ] {
            *text = text.trim().to_owned();
        }
        printer.tls = match self.tls.on {
            false => None,
            true => Some(Tls {
                roots: path(&self.tls.roots),
                identity: match (path(&self.tls.certificate), path(&self.tls.key)) {
                    (None, None) => None,
                    (Some(certificate), Some(key)) => Some(Identity { certificate, key }),
                    _ => {
                        return Err("Our own certificate needs both files, the certificate and \
                                    its key."
                            .into());
                    }
                },
                server_name: Some(self.tls.server_name.trim().to_owned()).filter(|n| !n.is_empty()),
            }),
        };
        printer.check()?;
        let is_taken = |p: &Printer| p.name == printer.name && self.old.as_ref() != Some(&p.name);
        if others.iter().any(is_taken) {
            return Err("There is a printer with this name already.".into());
        }
        Ok(printer)
    }

    pub fn picked(&mut self, file: CertificateFile, path: PathBuf) {
        *self.tls.file(file) = path.to_string_lossy().into_owned();
    }

    pub fn ui(&mut self, ui: &mut Ui) -> Wish {
        let mut wish = Wish::Nothing;
        let wide = ui.available_width();
        let half = (wide - ui.spacing().item_spacing.x) / 2.0;
        title(
            ui,
            match self.old {
                Some(_) => "DICOM printer",
                None => "New DICOM printer",
            },
        );
        let p = &mut self.printer;
        field(ui, "Name", &mut p.name, wide, "Film printer, 2nd floor");
        ui.horizontal(|ui| {
            field(ui, "Address", &mut p.host, wide - 78.0, "printer.example");
            named(ui, "Port", |ui| {
                let port = DragValue::new(&mut p.port).range(1..=65535);
                ui.add_sized([70.0, theme::CONTROL], port);
            });
        });
        ui.horizontal(|ui| {
            field(ui, "Its AE title", &mut p.ae_title, half, "PRINTER");
            field(ui, "Our AE title", &mut p.our_ae_title, half, "VIEWER");
        });
        hint(ui, "The printer may have to know our AE title and address.");
        ui.checkbox(&mut self.tls.on, "Secure connection (TLS)");
        if self.tls.on {
            wish = self.tls.ui(ui);
        }
        let p = &mut self.printer;
        ui.add_space(8.0);
        title(ui, "Film");
        ui.horizontal(|ui| {
            choice(
                ui,
                "Film size",
                &mut p.film,
                FilmSize::ALL,
                FilmSize::text,
                half,
            );
            choice(ui, "Medium", &mut p.medium, Medium::ALL, Medium::text, half);
        });
        ui.horizontal(|ui| {
            choice(ui, "Prints in", &mut p.color, Color::ALL, Color::text, half);
            named(ui, "Copies", |ui| {
                let copies = DragValue::new(&mut p.copies)
                    .range(1..=Printer::MOST_COPIES)
                    .speed(0.05);
                ui.add_sized([70.0, theme::CONTROL], copies);
            });
        });
        ui.checkbox(&mut self.more, "More settings");
        if self.more {
            more(ui, p, half);
        }
        ui.add_space(6.0);
        match &self.checked {
            _ if self.checking.is_some() => {
                ui.colored_label(theme::DIM, "Asking the printer");
            }
            Some(Ok(about)) => about_ui(ui, about, p.color),
            Some(Err(why)) => {
                ui.colored_label(theme::ERROR, why);
            }
            None => {}
        }
        wish
    }

    /// The question whether to remove it.
    pub fn removes_ui(&mut self, ui: &mut Ui) -> bool {
        match question(ui, "The settings of this printer are lost.", "Remove") {
            Answered::Yes => return true,
            Answered::No => self.removes = false,
            Answered::NotYet => {}
        }
        false
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        if let Some(cancel) = &self.checking {
            cancel.cancel();
        }
    }
}

impl TlsForm {
    fn file(&mut self, file: CertificateFile) -> &mut String {
        match file {
            CertificateFile::Roots => &mut self.roots,
            CertificateFile::Certificate => &mut self.certificate,
            CertificateFile::Key => &mut self.key,
        }
    }

    fn ui(&mut self, ui: &mut Ui) -> Wish {
        let mut wish = Wish::Nothing;
        let wide = ui.available_width();
        for (name, file, example) in [
            (
                "Trusted certificates (PEM)",
                CertificateFile::Roots,
                "Those of the system",
            ),
            (
                "Our certificate (PEM)",
                CertificateFile::Certificate,
                "If the printer asks",
            ),
            (
                "Key of our certificate (PEM)",
                CertificateFile::Key,
                "If the printer asks",
            ),
        ] {
            ui.horizontal(|ui| {
                field(ui, name, self.file(file), wide - 96.0, example);
                named(ui, "", |ui| {
                    if button(ui, "Choose…", true).clicked() {
                        wish = Wish::Pick(file);
                    }
                });
            });
        }
        field(
            ui,
            "Name in the certificate",
            &mut self.server_name,
            wide,
            "The address",
        );
        wish
    }
}

fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    now: &mut T,
    all: &[T],
    text: fn(T) -> &'static str,
    width: f32,
) {
    named(ui, name, |ui| {
        let made = ComboBox::from_id_salt(name)
            .width(width)
            .selected_text(text(*now))
            .show_ui(ui, |ui| {
                for one in all {
                    ui.selectable_value(now, *one, text(*one));
                }
            });
        made.response.on_hover_text(name);
    });
}

fn more(ui: &mut Ui, p: &mut Printer, half: f32) {
    ui.horizontal(|ui| {
        let all = Destination::ALL;
        choice(
            ui,
            "Film goes to",
            &mut p.destination,
            all,
            Destination::text,
            half,
        );
        choice(
            ui,
            "Priority",
            &mut p.priority,
            Priority::ALL,
            Priority::text,
            half,
        );
    });
    ui.horizontal(|ui| {
        named(ui, "Dots per inch", |ui| {
            let [low, high] = Printer::DPI;
            let dpi = DragValue::new(&mut p.dpi).range(low..=high).max_decimals(1);
            ui.add_sized([half, theme::CONTROL], dpi);
        });
        named(ui, "Edge that stays empty", |ui| {
            let [low, high] = Printer::EDGE;
            let edge = DragValue::new(&mut p.edge)
                .range(low..=high)
                .speed(0.1)
                .max_decimals(1)
                .suffix(" mm");
            ui.add_sized([half, theme::CONTROL], edge);
        });
    });
    hint(
        ui,
        "Both are in the DICOM Conformance Statement of the printer. With wrong numbers it \
         changes the size of the page.",
    );
    ui.horizontal(|ui| {
        let all = Magnification::ALL;
        choice(
            ui,
            "Enlarging",
            &mut p.magnification,
            all,
            Magnification::text,
            half,
        );
        named(ui, "Greatest density", |ui| {
            ui.horizontal(|ui| {
                let mut on = p.max_density.is_some();
                let before = on;
                ui.checkbox(&mut on, "");
                if on != before {
                    p.max_density = on.then_some(300);
                }
                match &mut p.max_density {
                    Some(density) => {
                        let mut value = f64::from(*density) / 100.0;
                        let field = DragValue::new(&mut value)
                            .range(0.01..=5.0)
                            .speed(0.01)
                            .fixed_decimals(2);
                        ui.add_sized([70.0, theme::CONTROL], field);
                        *density = (value * 100.0).round() as u16;
                    }
                    None => {
                        ui.colored_label(theme::DIM, "Up to the printer");
                    }
                }
            });
        });
    });
    let wide = ui.available_width();
    field(
        ui,
        "Configuration information",
        &mut p.configuration,
        wide,
        "Only if its maker says so",
    );
}

/// What the printer has answered.
fn about_ui(ui: &mut Ui, about: &About, color: Color) {
    let model = match about.model.as_str() {
        "" => "The printer answers.".to_owned(),
        model => format!("The printer answers: {model}."),
    };
    ui.colored_label(theme::ACCENT, model);
    let info = match about.info.as_str() {
        "" => String::new(),
        info => format!(": {info}"),
    };
    match about.status.as_str() {
        "FAILURE" => {
            ui.colored_label(theme::ERROR, format!("It reports a failure{info}."));
        }
        "WARNING" => warn(ui, &format!("It reports a warning{info}.")),
        _ => {}
    }
    let missing = match color {
        Color::Grey if !about.grey => "It does not print in grey.",
        Color::Rgb if !about.color => "It does not print in colour.",
        Color::Grey if !about.lut => {
            "It has its own curve for greys, which may differ from the screen."
        }
        _ => return,
    };
    warn(ui, missing);
}
