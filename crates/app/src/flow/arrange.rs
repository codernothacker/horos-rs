//! Hanging protocols, workspaces and changed keys. Data: `examples/make_test_data/compare.rs`.

use super::base::ShowTab;
use super::browser::Narrow;
use super::viewer::Act;
use super::{Stage, Step};
use crate::app::App;
use crate::arrange::{KEYS, PROTOCOLS, WORKSPACES, Wish};
use crate::feature::{Feature, FeatureTab, Kind, Request};
use crate::keys;
use crate::viewer::StudyView;
use eframe::egui::{Context, Event, Key, Modifiers};
use viewer_engine::{Command, Grid, HangingProtocol, LayoutRule, OpeningWindow, Previous};
use viewer_library::StudyId;

const NAME: &str = "Chest with the previous one";
const WORKSPACE: &str = "Before the meeting";

fn widths(steps: &mut Vec<Box<dyn Step>>) {
    for width in [1000.0, 1600.0, 2752.0] {
        steps.push(Box::new(Narrow(width)));
    }
}

pub fn steps() -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = vec![Box::new(Act {
        name: "protocol",
        begin: |_, app, _| {
            app.settings_mut().viewer.protocols.0.insert(0, protocol());
            Ok(())
        },
        check: |_, _| Ok(()),
    })];
    let tab = FeatureTab(Kind::Arrange, PROTOCOLS);
    steps.push(Box::new(ShowTab::new("hanging-protocols", tab, |_| {
        Ok(Request::Show(FeatureTab(Kind::Arrange, PROTOCOLS)))
    })));
    widths(&mut steps);
    steps.push(Box::new(Act {
        name: "opened-by-protocol",
        begin: |stage, app, _| {
            stage.tab = None;
            stage.view = app.open(study(app, "Now")?, None);
            Ok(())
        },
        check: opened_by_protocol,
    }));
    widths(&mut steps);
    steps.push(Box::new(Act {
        name: "arranged",
        begin: |stage, app, _| {
            let view = stage.view_mut(app)?;
            view.apply(Command::GoTo(14));
            view.apply(Command::ToggleInvert);
            Ok(())
        },
        check: |stage, app| expect("image and inverted", &state(stage, app)?, &(14, true)),
    }));
    steps.push(Box::new(OnPage {
        name: "save-workspace",
        tab: WORKSPACES,
        begin: |stage, app| {
            app.save_workspace_from(stage.view);
            stage.tab = Some(FeatureTab(Kind::Arrange, WORKSPACES));
        },
        done: |app| app.features.arrange.settled(),
    }));
    steps.push(Box::new(OnPage {
        name: "saved-workspace",
        tab: WORKSPACES,
        begin: |_, app| app.features.arrange.wish(Wish::Save(WORKSPACE.into())),
        done: |app| app.features.arrange.settled() && app.features.arrange.has(WORKSPACE),
    }));
    widths(&mut steps);
    steps.push(Box::new(Act {
        name: "another-patient",
        begin: |stage, app, _| {
            stage.tab = None;
            let views: Vec<_> = app.open_views();
            for view in views {
                app.close_view(view);
            }
            stage.view = app.open(study(app, "Sagittal only")?, None);
            Ok(())
        },
        check: |_, app| expect("studies", &app.open_views().len(), &1),
    }));
    steps.push(Box::new(OpenWorkspace));
    steps.push(Box::new(Act {
        name: "workspace-is-back",
        begin: |stage, app, _| {
            stage.tab = None;
            stage.view = app.open(study(app, "Now")?, None);
            Ok(())
        },
        check: |stage, app| {
            expect("image and inverted", &state(stage, app)?, &(14, true))?;
            let mut open: Vec<StudyId> = Vec::new();
            for view in app.open_views() {
                open.extend(app.view(view).map(|v| v.study));
            }
            let mut wanted = vec![study(app, "Now")?, study(app, "Same coordinates")?];
            open.sort_unstable_by_key(|s| s.0);
            wanted.sort_unstable_by_key(|s| s.0);
            expect("studies", &open, &wanted)
        },
    }));
    steps.push(Box::new(Act {
        name: "changed-key",
        begin: |_, app, ctx| {
            let keys = &mut app.settings_mut().keys;
            let invert = keys::action("invert").ok_or("no such function")?;
            let key = keys::Chord::new(Modifiers::NONE, Key::N);
            keys.give(invert, key, keys.keys(invert).first().copied());
            keys::use_settings(keys);
            ctx.input_mut(|i| {
                i.events.push(Event::Key {
                    key: Key::N,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            });
            Ok(())
        },
        // It was inverted.
        check: |stage, app| expect("image and inverted", &state(stage, app)?, &(14, false)),
    }));
    steps.push(Box::new(OnPage {
        name: "keyboard-shortcuts",
        tab: KEYS,
        begin: |stage, app| {
            (stage.view, stage.tab) = (None, Some(FeatureTab(Kind::Arrange, KEYS)));
            app.request(Request::Show(FeatureTab(Kind::Arrange, KEYS)));
        },
        done: |app| app.features.arrange.settled(),
    }));
    widths(&mut steps);
    steps
}

/// On a page. The studies are behind it, and are not drawn.
struct OnPage {
    name: &'static str,
    tab: u32,
    begin: fn(&mut Stage, &mut App),
    done: fn(&App) -> bool,
}

impl Step for OnPage {
    fn name(&self) -> String {
        self.name.into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &Context) -> Result<(), String> {
        (self.begin)(stage, app);
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &Context) -> Result<bool, String> {
        let page = FeatureTab(Kind::Arrange, self.tab);
        Ok(app.feature_window(page) == Some(false) && (self.done)(app))
    }
}

/// In the place of the study of the other patient.
struct OpenWorkspace;

impl Step for OpenWorkspace {
    fn name(&self) -> String {
        "open-workspace".into()
    }

    fn begin(&mut self, stage: &mut Stage, app: &mut App, _: &Context) -> Result<(), String> {
        (stage.view, stage.tab) = (None, Some(FeatureTab(Kind::Arrange, WORKSPACES)));
        app.request(Request::Show(FeatureTab(Kind::Arrange, WORKSPACES)));
        app.features.arrange.wish(Wish::Open(WORKSPACE.into()));
        Ok(())
    }

    fn done(&mut self, _: &mut Stage, app: &mut App, _: &Context) -> Result<bool, String> {
        let there = app.view_of(study(app, "Now")?).is_some();
        Ok(there && app.views_settled())
    }
}

fn protocol() -> HangingProtocol {
    HangingProtocol {
        modalities: vec!["CT".into()],
        descriptions: vec!["now".into()],
        layout: LayoutRule::Grid(Grid::new(1, 2)),
        repeat: true,
        window: OpeningWindow::Values {
            center: 100.0,
            width: 1000.0,
        },
        previous: Some(Previous {
            same_modality: true,
            same_description: false,
        }),
        ..HangingProtocol::named(NAME)
    }
}

fn study(app: &App, name: &str) -> Result<StudyId, String> {
    let all = app.browser.total().unwrap_or(0);
    let mut rows = (0..all).filter_map(|i| app.browser.row(i));
    let row = rows.find(|r| r.description == name);
    Ok(row.ok_or("no such study")?.id)
}

/// Image from 0, and whether it is inverted.
fn state(stage: &Stage, app: &App) -> Result<(usize, bool), String> {
    let view = stage.view(app).ok_or("no open study")?;
    let content = view.active().ok_or("no series")?;
    let state = content.viewport.state();
    Ok((state.frame, state.invert))
}

fn opened_by_protocol(stage: &mut Stage, app: &mut App) -> Result<(), String> {
    let view = stage.view.ok_or("no open study")?;
    let previous = app.pair_of(view).map(|p| p.other(view));
    let previous = previous.ok_or("the previous study is not beside it")?;
    let found = app.view(previous).map(|v| v.study);
    expect("previous", &found, &Some(study(app, "Same coordinates")?))?;
    let v = app.view(view).ok_or("no open study")?;
    expect("protocol", &v.protocol(), &Some(NAME))?;
    let window = |v: &StudyView| {
        let window = v.active()?.viewport.windowing()?.window;
        Some((window.center, window.width))
    };
    expect("windows", &v.tiles().len(), &2)?;
    expect("level and width", &window(v), &Some((100.0, 1000.0)))
}

fn expect<T: PartialEq + std::fmt::Debug>(what: &str, found: &T, wanted: &T) -> Result<(), String> {
    super::viewer::expect(
        what,
        std::slice::from_ref(found),
        std::slice::from_ref(wanted),
    )
}
