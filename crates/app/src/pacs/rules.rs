//! Routing rules: studies that are sent on by themselves.

use super::Common;
use super::auto::earlier_choice;
use super::form::window;
use super::widgets::{Answered, button, field, hint, main_button, named, question, title, warn};
use crate::browser::filter::FilterForm;
use crate::theme;
use eframe::egui::{Align, ComboBox, Ui, vec2};
use viewer_library::StudyFilter;
use viewer_pacs::{Earlier, NodeId, RuleConfig, RuleId, Schedule, Trigger};

/// A new rule as typed.
#[derive(Clone, PartialEq)]
pub struct RuleForm {
    pub name: String,
    pub node: Option<NodeId>,
    pub trigger: Trigger,
    /// Which studies.
    pub filter: FilterForm,
    pub images_only: bool,
    pub earlier: Option<Earlier>,
    pub daily: bool,
    pub from: String,
    pub to: String,
}

impl Default for RuleForm {
    fn default() -> Self {
        Self {
            name: String::new(),
            node: None,
            trigger: Trigger::Received,
            filter: FilterForm::default(),
            images_only: false,
            earlier: None,
            daily: false,
            from: "20:00".into(),
            to: "06:00".into(),
        }
    }
}

impl RuleForm {
    pub fn read(&self) -> Result<RuleConfig, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("A rule needs a name.".into());
        }
        Ok(RuleConfig {
            name: name.into(),
            enabled: true,
            node: self.node.ok_or("Choose a node.")?,
            filter: self.filter.read()?,
            trigger: self.trigger,
            images_only: self.images_only,
            schedule: match self.daily {
                true => Schedule::Daily(window(&self.from, &self.to)?),
                false => Schedule::Now,
            },
            earlier: self.earlier,
        })
    }
}

#[derive(Default)]
pub struct Rules {
    pub form: Option<RuleForm>,
    /// The form was opened, and may lie below what can be seen.
    pub scroll: bool,
    wrong: Option<String>,
    /// What the user has to agree to: a new rule, or an old one that is switched on.
    pub asks: Option<(Option<RuleId>, Box<RuleConfig>)>,
    removes: Option<RuleId>,
}

fn trigger_text(trigger: Trigger) -> &'static str {
    match trigger {
        Trigger::Received => "received from the network",
        Trigger::Imported => "imported from files",
        Trigger::Both => "received or imported",
    }
}

/// What the rule does, without the values of conditions that can name a patient.
pub fn rule_text(rule: &RuleConfig, node: &str) -> String {
    text(rule, node, &format!(" {}", trigger_text(rule.trigger)))
}

/// What it does with studies that the user has chosen, wherever they came from.
pub fn by_hand_text(rule: &RuleConfig, node: &str) -> String {
    text(rule, node, "")
}

fn text(rule: &RuleConfig, node: &str, trigger: &str) -> String {
    let only_modalities = StudyFilter {
        modalities: rule.filter.modalities.clone(),
        ..StudyFilter::default()
    };
    let which = match (rule.filter == only_modalities, &rule.filter.modalities) {
        (false, _) => ("Studies that match its conditions".to_owned(), "are"),
        (true, m) if m.is_empty() => ("Every study".into(), "is"),
        (true, m) => (format!("Every study with {}", m.join(" or ")), "is"),
    };
    let (which, is) = which;
    let what = if rule.images_only {
        ", images only,"
    } else {
        ""
    };
    let when = match rule.schedule {
        Schedule::Now => "at once".to_owned(),
        Schedule::After(d) => format!("after {} minutes", d.as_secs() / 60),
        Schedule::Daily(w) => {
            let t = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
            format!("between {} and {}", t(w.from), t(w.to))
        }
    };
    let earlier = match rule.earlier {
        None => String::new(),
        Some(e) => {
            let like = match (e.same_modality, e.same_description) {
                (false, false) => "",
                (true, false) => " with the same modality",
                (false, true) => " with the same description",
                (true, true) => " with the same modality or description",
            };
            let studies = match e.count {
                1 => "The last earlier study".to_owned(),
                n => format!("Up to {n} earlier studies"),
            };
            let goes = if e.count == 1 { "goes" } else { "go" };
            format!(" {studies} of the same patient{like} {goes} along.")
        }
    };
    format!("{which}{trigger}{what} {is} sent to {node} {when}.{earlier}")
}

impl Rules {
    fn store(rule: Option<RuleId>, config: RuleConfig, common: &Common) {
        common.change("The rule cannot be stored", move |s| match rule {
            Some(id) => s.update_rule(id, &config),
            None => s.add_rule(&config).map(drop),
        });
        common.read_rules();
    }

    /// Opens the form for a new rule.
    pub fn begin(&mut self, common: &Common) {
        common.read_modalities();
        self.form = Some(RuleForm::default());
        self.scroll = true;
    }

    pub fn ui(&mut self, ui: &mut Ui, common: &Common) {
        title(ui, "Sending on by itself");
        hint(
            ui,
            "A rule sends studies that arrive from now on to a node. Nothing is sent back to where it came from.",
        );
        for rule in &common.rules {
            let node = common.node_name(rule.config.node);
            ui.horizontal_wrapped(|ui| {
                let mut on = rule.config.enabled;
                if ui.checkbox(&mut on, rule.config.name.as_str()).changed() {
                    let config = RuleConfig {
                        enabled: on,
                        ..rule.config.clone()
                    };
                    if on {
                        self.asks = Some((Some(rule.id), Box::new(config)));
                    } else {
                        Self::store(Some(rule.id), config, common);
                    }
                }
                ui.colored_label(theme::DIM, rule_text(&rule.config, &node));
                if button(ui, "Remove rule", true).clicked() {
                    self.removes = Some(rule.id);
                }
            });
        }
        if let Some(rule) = self.removes {
            match question(ui, "What it has queued is still sent.", "Remove the rule") {
                Answered::Yes => {
                    self.removes = None;
                    common.change("The rule cannot be removed", move |s| s.remove_rule(rule));
                    common.read_rules();
                }
                Answered::No => self.removes = None,
                Answered::NotYet => {}
            }
        }
        if self.form.is_none() {
            let nodes = common.nodes.iter().any(|n| n.config.for_send);
            if button(ui, "New rule", nodes).clicked() {
                self.begin(common);
            }
        }
        self.new_rule(ui, common);
        if let Some((rule, config)) = &self.asks {
            let node = common.node_name(config.node);
            let mut text = format!("{} Nobody is asked before that.", rule_text(config, &node));
            if common.is_plain(config.node) {
                text += " The connection is not encrypted.";
            }
            match question(ui, &text, "Use this rule") {
                Answered::Yes => {
                    Self::store(*rule, (**config).clone(), common);
                    self.asks = None;
                    self.form = None;
                }
                Answered::No => self.asks = None,
                Answered::NotYet => {}
            }
        }
    }

    fn new_rule(&mut self, ui: &mut Ui, common: &Common) {
        let Some(form) = &mut self.form else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
            field(ui, "Name of the rule", &mut form.name, 140.0, "");
            named(ui, "Studies", |ui| {
                ComboBox::from_id_salt("rule-trigger")
                    .selected_text(trigger_text(form.trigger))
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for t in [Trigger::Received, Trigger::Imported, Trigger::Both] {
                            ui.selectable_value(&mut form.trigger, t, trigger_text(t));
                        }
                    });
            });
            named(ui, "To", |ui| {
                super::send::node_box(ui, "rule-node", &mut form.node, common);
            });
        });
        hint(
            ui,
            "Only studies that meet all of these conditions. Without any, every study is sent.",
        );
        form.filter.ui(ui, &common.modalities, true);
        ui.checkbox(
            &mut form.images_only,
            "Leave out reports and other objects without images",
        );
        earlier_choice(ui, &mut form.earlier);
        if form.earlier.is_some() {
            hint(
                ui,
                "Those that are in the library, whether they meet the conditions or not. Each is sent once.",
            );
        }
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut form.daily, "Only at this time of day");
            if form.daily {
                field(ui, "Begin", &mut form.from, 60.0, "20:00");
                field(ui, "End", &mut form.to, 60.0, "06:00");
            }
        });
        if common.nodes.is_empty() {
            warn(ui, "There is no node to send to.");
        }
        let (mut add, mut cancel) = (false, false);
        ui.horizontal(|ui| {
            add = main_button(ui, "Add rule", self.asks.is_none()).clicked();
            let discard = button(ui, "Discard", true);
            if std::mem::take(&mut self.scroll) {
                // At once, so that nothing moves away under the pointer.
                let now = eframe::egui::style::ScrollAnimation::none();
                discard.scroll_to_me_animation(Some(Align::BOTTOM), now);
            }
            cancel = discard.clicked();
        });
        if add {
            match form.read() {
                Ok(config) => {
                    self.wrong = None;
                    self.asks = Some((None, Box::new(config)));
                }
                Err(e) => self.wrong = Some(e),
            }
        }
        if cancel {
            (self.form, self.wrong, self.asks) = (None, None, None);
        }
        if let Some(wrong) = &self.wrong {
            ui.colored_label(theme::ERROR, wrong);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_says_what_it_does_and_names_no_patient() {
        let mut form = RuleForm {
            name: "Backup".into(),
            node: Some(NodeId(1)),
            ..RuleForm::default()
        };
        let mut rule = form.read().unwrap();
        let text = rule_text(&rule, "Archive");
        assert_eq!(
            text,
            "Every study received from the network is sent to Archive at once."
        );
        rule.earlier = Some(Earlier {
            count: 1,
            same_modality: true,
            same_description: false,
        });
        assert_eq!(
            by_hand_text(&rule, "Archive"),
            "Every study is sent to Archive at once. The last earlier study of the same patient \
             with the same modality goes along."
        );
        rule.filter.patient_name = "Doe".into();
        let text = rule_text(&rule, "Archive");
        assert!(text.starts_with("Studies that match its conditions") && !text.contains("Doe"));
        form.filter.plain.modalities = vec!["CT".into()];
        form.daily = true;
        let text = rule_text(&form.read().unwrap(), "Archive");
        assert!(text.contains("with CT") && text.contains("between 20:00 and 06:00"));
        form.from = "x".into();
        assert!(form.read().is_err());
        assert!(RuleForm::default().read().is_err());
    }
}
