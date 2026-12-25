use super::*;
use crate::feature::{FeatureTab, Kind};
use crate::settings::Settings;
use crate::testing::make_test_data::compare;
use crate::testing::*;
use crate::viewer::{Protocols, StudyView, ViewId};
use egui_kittest::kittest::Queryable;
use viewer_engine::{
    Grid, HangingProtocol, LayoutRule, OpeningWindow, Previous, SeriesRule, WindowChoice,
};
use viewer_library::StudyId;

fn program(folder: &std::path::Path) -> Program {
    let mut p = with_data(folder, compare::STUDIES, compare::make);
    app(&mut p).report = None;
    p
}

/// Studies behind other tabs are not read further.
fn in_sight(a: &crate::app::App) -> bool {
    a.views().all(|v| v.settled() || !a.is_in_front(v.id))
}

fn study(p: &mut Program, name: &str) -> StudyId {
    let a = app(p);
    let mut rows = (0..compare::STUDIES).filter_map(|i| a.browser.row(i));
    rows.find(|r| r.description == name).unwrap().id
}

fn settled(p: &mut Program) {
    until(p, "studies", |a| {
        in_sight(a) && a.features.arrange.settled()
    });
    p.run_steps(4);
    until(p, "studies", in_sight);
}

fn show(p: &mut Program, tab: u32) {
    app(p).request(Request::Show(FeatureTab(Kind::Arrange, tab)));
    p.run_steps(4);
}

fn click(p: &mut Program, name: &str) {
    p.get_by_label(name).scroll_to_me();
    p.run_steps(4);
    p.get_by_label(name).click();
    p.run_steps(4);
}

fn use_protocols(p: &mut Program, all: Vec<HangingProtocol>) {
    app(p).settings_mut().viewer.protocols = Protocols(all);
}

#[test]
fn a_study_opens_as_the_protocol_says() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let mut ct = HangingProtocol {
        modalities: vec!["CT".into()],
        descriptions: vec!["same COORD".into()],
        layout: LayoutRule::Grid(Grid::new(2, 2)),
        tiling: Grid::new(1, 2),
        window: OpeningWindow::Values {
            center: -500.0,
            width: 1400.0,
        },
        sync: Some(false),
        propagate: Some(true),
        keep_empty: true,
        series: vec![SeriesRule {
            description: vec!["nothing has this".into()],
            ..SeriesRule::default()
        }],
        ..HangingProtocol::named("Lung")
    };
    use_protocols(&mut p, vec![HangingProtocol::named("One"), ct.clone()]);
    let same = study(&mut p, "Same coordinates");
    let id = app(&mut p).open(same, None).unwrap();
    settled(&mut p);
    let v = app(&mut p).view(id).unwrap();
    assert_eq!((v.protocol(), v.tiles().len()), (Some("Lung"), 4));
    // The place of the series that is not there is empty, and stays so.
    assert!(v.tile_series(0).is_none() && v.tile_series(1).is_some());
    assert_eq!(v.active_tile(), 1);
    let content = v.active().unwrap();
    let window = content.viewport.windowing().unwrap().window;
    assert_eq!((window.center, window.width), (-500.0, 1400.0));
    assert_eq!(content.grid(), Grid::new(1, 2));
    let s = &app(&mut p).settings_mut().viewer;
    assert_eq!(
        (s.sync_position, s.sync_window, s.sync_zoom),
        (false, true, true)
    );
    app(&mut p).with_view(id, StudyView::read);
    settled(&mut p);
    assert!(app(&mut p).view(id).unwrap().tile_series(0).is_none());

    // One without anything special, and full dynamic.
    app(&mut p).close_view(id);
    ct.window = OpeningWindow::FullDynamic;
    ct.keep_empty = false;
    ct.repeat = true;
    use_protocols(&mut p, vec![ct]);
    let id = app(&mut p).open(same, None).unwrap();
    settled(&mut p);
    let v = app(&mut p).view(id).unwrap();
    let state = v.active().unwrap().viewport.state().clone();
    assert_eq!(state.window, WindowChoice::AutoRange);
    assert!((0..4).all(|i| v.tile_series(i).is_some()));
    // No protocol at all.
    app(&mut p).close_view(id);
    use_protocols(&mut p, Vec::new());
    let id = app(&mut p).open(same, None).unwrap();
    settled(&mut p);
    assert_eq!(app(&mut p).view(id).unwrap().tiles().len(), 1);
}

#[test]
fn the_previous_study_opens_beside_and_leaves_with_its_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let previous = Previous {
        same_modality: true,
        same_description: false,
    };
    let protocol = HangingProtocol {
        previous: Some(previous),
        ..HangingProtocol::named("With the previous one")
    };
    use_protocols(&mut p, vec![protocol]);
    let now = study(&mut p, "Now");
    let id = app(&mut p).open(now, None).unwrap();
    until(&mut p, "previous", |a| a.pair_of(id).is_some());
    settled(&mut p);
    let a = app(&mut p);
    let studies: Vec<StudyId> = a.views().map(|v| v.study).collect();
    let same = study(&mut p, "Same coordinates");
    // The latest one, and not one more for that.
    assert_eq!(studies, [now, same]);
    assert!(app(&mut p).is_in_front(id));

    // The next patient does not stand beside the one before.
    p.step();
    app(&mut p).view_request(id, crate::viewer::ViewRequest::OtherPatient(true));
    let first = |a: &crate::app::App| a.views().next().map(|v| v.study);
    until(&mut p, "answer", |a| {
        first(a) != Some(now) || a.trouble.is_some()
    });
    settled(&mut p);
    if app(&mut p).trouble.is_none() {
        assert!(
            app(&mut p)
                .views()
                .all(|v| v.study != now && v.study != same)
        );
    }

    // Somebody with another name is not the same patient.
    let views: Vec<ViewId> = app(&mut p).views().map(|v| v.id).collect();
    for view in views {
        app(&mut p).close_view(view);
    }
    let without = study(&mut p, "Sagittal only");
    app(&mut p).open(without, None).unwrap();
    settled(&mut p);
    assert_eq!(app(&mut p).views().count(), 1);
}

#[test]
fn protocols_are_edited_on_their_page_and_chosen_in_the_menu() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    show(&mut p, PROTOCOLS);
    click(&mut p, "New");
    let field = p.get_by_label("Name");
    field.focus();
    p.run_steps(2);
    p.key_press_modifiers(eframe::egui::Modifiers::COMMAND, eframe::egui::Key::A);
    p.get_by_label("Name").type_text("Two windows");
    p.run_steps(3);
    let texts = "One of these texts";
    assert!(p.query_by_label_contains(texts).is_some());
    p.get_by_label("Study descriptions").focus();
    p.run_steps(2);
    p.get_by_label("Study descriptions").type_text("same, Now,");
    p.run_steps(3);
    let all = app(&mut p).settings_mut().viewer.protocols.0.clone();
    let new = all.last().unwrap();
    assert_eq!(new.name, "Two windows");
    assert_eq!(new.descriptions, ["same", "Now"]);
    click(
        &mut p,
        "Show series again when there are fewer than windows",
    );
    // It is in the file soon.
    until(&mut p, "file", |a| {
        let all = Settings::load(a.folder()).viewer.protocols.0;
        all.last()
            .is_some_and(|p| p.repeat && p.name == "Two windows")
    });
    click(&mut p, "Delete\u{2026}");
    click(&mut p, "Cancel");
    assert_eq!(app(&mut p).settings_mut().viewer.protocols.0, {
        let mut all = all.clone();
        all.last_mut().unwrap().repeat = true;
        all
    });
    app(&mut p)
        .settings_mut()
        .viewer
        .protocols
        .0
        .last_mut()
        .unwrap()
        .layout = LayoutRule::Grid(Grid::new(1, 2));

    // The best one is used, and another one can be chosen.
    let now = study(&mut p, "Now");
    let id = app(&mut p).open(now, None).unwrap();
    settled(&mut p);
    assert_eq!(
        app(&mut p).view(id).unwrap().protocol(),
        Some("Two windows")
    );
    let one = app(&mut p).settings_mut().viewer.protocols.0.clone();
    let one = one.into_iter().find(|p| p.name == "One series").unwrap();
    app(&mut p).with_view(id, |v, services| v.apply_protocol(&one, services));
    settled(&mut p);
    let v = app(&mut p).view(id).unwrap();
    assert_eq!((v.protocol(), v.tiles().len()), (Some("One series"), 1));
}

#[test]
fn settings_with_strange_protocols_are_read() {
    let folder = tempfile::tempdir().unwrap();
    let read = |protocols: &str| {
        let text = format!(r#"{{"viewer": {{"hide_identity": true, "protocols": {protocols}}}}}"#);
        std::fs::write(folder.path().join("viewer-settings.json"), text).unwrap();
        let s = Settings::load(folder.path());
        assert!(s.viewer.hide_identity, "{protocols}");
        s.viewer.protocols.0
    };
    let usual = HangingProtocol::defaults();
    for damaged in ["7", "null", "{}", r#"[1, {"name": 5}]"#] {
        assert_eq!(read(damaged), usual, "{damaged}");
    }
    assert_eq!(read("[]"), []);
    let some = read(r#"[{"name": "a", "layout": {"all_series": {"max": 99}}, "x": 1}, 5]"#);
    assert_eq!(some.len(), 1);
    assert_eq!(some[0].layout, LayoutRule::AllSeries { max: 16 });
}

#[test]
fn a_workspace_is_saved_and_brings_everything_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path());
    let [now, same, other] =
        ["Now", "Same coordinates", "Sagittal only"].map(|name| study(&mut p, name));
    let first = app(&mut p).open(now, None).unwrap();
    let second = app(&mut p).open(same, None).unwrap();
    settled(&mut p);
    app(&mut p).set_layout(second, 1, 2);
    settled(&mut p);
    app(&mut p).link(first, second);
    let v = app(&mut p).view_mut(first).unwrap();
    v.apply(viewer_engine::Command::ToggleInvert);
    v.apply(viewer_engine::Command::GoTo(7));
    settled(&mut p);
    app(&mut p).open(other, None).unwrap();
    settled(&mut p);
    app(&mut p).open(now, None).unwrap();
    p.run_steps(3);

    show_menu_bar(&mut p);
    choose(&mut p, "Window", "Save Workspace State\u{2026}");
    until(&mut p, "page", |a| a.features.arrange.settled());
    p.get_by_label("Name of the workspace").focus();
    p.run_steps(2);
    p.get_by_label("Name of the workspace")
        .type_text("Before surgery");
    p.run_steps(2);
    p.get_by_label("Save Workspace").click();
    until(&mut p, "saved", |a| {
        let names = a.features.arrange.workspaces.names();
        names == ["Before surgery"] && a.features.arrange.settled()
    });
    let said = app(&mut p)
        .features
        .arrange
        .workspaces_mut()
        .said()
        .cloned();
    assert!(said.unwrap().0.contains("of other patients were left out"));
    p.run_steps(3);

    // Something else is open now, and one of its studies in another way.
    app(&mut p).close_view(second);
    let v = app(&mut p).view_mut(first).unwrap();
    v.apply(viewer_engine::Command::Reset);
    v.apply(viewer_engine::Command::GoTo(2));
    p.run_steps(3);
    click(&mut p, "Open workspace Before surgery");
    until(&mut p, "opened", |a| a.view_of(same).is_some());
    settled(&mut p);
    let a = app(&mut p);
    let studies: Vec<StudyId> = a.views().map(|v| v.study).collect();
    assert!(studies.contains(&now) && studies.contains(&same) && studies.len() == 2);
    let view = a.view_of(now).unwrap();
    let state = a
        .view(view)
        .unwrap()
        .active()
        .unwrap()
        .viewport
        .state()
        .clone();
    assert_eq!((state.frame, state.invert), (7, true));
    assert!(a.pair_of(view).is_some() && a.is_in_front(view));
    let beside = a.view(a.view_of(same).unwrap()).unwrap();
    assert_eq!(beside.tiles().len(), 2);
    assert_eq!(a.notice, None);

    // Rename and delete.
    show(&mut p, WORKSPACES);
    click(&mut p, "Delete Before surgery");
    click(&mut p, "Delete Workspace");
    until(&mut p, "deleted", |a| {
        a.features.arrange.workspaces.names().is_empty() && a.features.arrange.settled()
    });
}
