//! The tabs of PACS against servers on loopback ports: a second PACS service, which receives
//! with `viewer-net`, and an archive of our own in `peer.rs`.
//!
//! `pem/` holds a certificate for 127.0.0.1 with its key, made for these tests only. The keys
//! of the two authorities were thrown away.

mod peer;
mod whole_day;

use super::form::ListenerForm;
use super::*;
use crate::app::App;
use crate::testing::*;
use crate::viewer::StudyView;
use eframe::egui;
use egui_kittest::kittest::{NodeT, Queryable};
use peer::{Archive, Manner};
use std::net::TcpListener;
use std::path::Path;
use tempfile::TempDir;
use viewer_library::StudyQuery;
use viewer_pacs::{
    ActivityKind, ListenerTls, NodeConfig, NodeTls, QueryEnd, Reason, RetrieveEnd, TlsIdentity,
};

fn desk(app: &App) -> &Desk {
    app.features.pacs.desk.as_ref().expect("started")
}

fn with_desk<R>(p: &mut Program, work: impl FnOnce(&mut Desk, &mut FeatureContext) -> R) -> R {
    let done = app(p).with_features(|f, cx| work(f.pacs.desk.as_mut().expect("started"), cx));
    done.expect("the library is open")
}

/// The program with the made-up studies, and with these nodes.
fn program(folder: &Path, nodes: &[NodeConfig]) -> Program {
    let mut p = with_data(folder, 2, make_test_data::pacs::make);
    app(&mut p).report = None;
    until(&mut p, "service", |a| desk(a).is_open());
    let (nodes, n) = (nodes.to_vec(), nodes.len());
    with_desk(&mut p, move |d, _| {
        d.common.link.ask(move |service, _| {
            for node in &nodes {
                service.add_node(node).unwrap();
            }
        });
        d.common.read_all();
    });
    until(&mut p, "nodes", |a| desk(a).common.nodes.len() == n);
    p
}

fn tab(p: &mut Program, tab: u32) {
    app(p).request(Request::Show(FeatureTab(Kind::Pacs, tab)));
    p.step();
    p.step();
}

fn archive(manner: Manner) -> Archive {
    let files: Vec<_> = make_test_data::pacs::archive();
    let files: Vec<_> = files.into_iter().map(|f| f.1).collect();
    Archive::start(&files, manner)
}

fn node(name: &str, port: u16) -> NodeConfig {
    NodeConfig::new(name, "127.0.0.1", port, name.to_uppercase())
}

/// Nobody listens there.
fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn search(p: &mut Program, sure: bool) {
    with_desk(p, |d, cx| d.query.search(&d.common, cx, sure));
    p.step();
}

fn searched(p: &mut Program) {
    until(p, "search", |a| !desk(a).query.is_running());
}

/// The node with this name.
fn id(p: &mut Program, name: &str) -> NodeId {
    let nodes = &desk(app(p)).common.nodes;
    nodes.iter().find(|n| n.config.name == name).unwrap().id
}

fn select(p: &mut Program, patient: &str) {
    with_desk(p, |d, _| {
        let row = d.query.rows.iter().find(|r| r.study.patient_id == patient);
        let key = row.expect("found").key();
        d.query.select(Some(key));
    });
    p.step();
}

fn study_of(p: &mut Program, patient: &str) -> StudyId {
    let library = app(p).library().unwrap();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    rows.iter().find(|r| r.patient_id == patient).unwrap().id
}

/// Another viewer that receives.
struct Other {
    service: PacsService,
    library: Library,
    port: u16,
    _folder: TempDir,
}

impl Other {
    fn start(tls: Option<ListenerTls>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let library = Library::open(folder.path()).unwrap();
        let service = PacsService::open(library.clone()).unwrap();
        let mut settings = service.settings();
        settings.listener.enabled = true;
        settings.listener.port = free_port();
        settings.listener.tls = tls;
        service.set_settings(&settings).unwrap();
        let started = Instant::now();
        while !matches!(service.listener_state(), ListenerState::Running { .. }) {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
        Self {
            port: settings.listener.port,
            service,
            library,
            _folder: folder,
        }
    }

    fn images(&self) -> u32 {
        let rows = self.library.studies(&StudyQuery::default()).unwrap().rows;
        rows.iter().map(|r| r.image_count).sum()
    }

    fn node(&self, name: &str) -> NodeConfig {
        let mut config = node(name, self.port);
        config.ae_title = self.service.settings().ae_title;
        config
    }
}

fn can_be_opened_again(library: &Path) {
    let since = Instant::now();
    while let Err(e) = Library::open(library) {
        assert!(since.elapsed() < Duration::from_secs(10), "{e}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_node_is_entered_tested_and_stored() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[]);
    tab(&mut p, SETTINGS);
    let fill = |p: &mut Program, name: &str, text: &str| {
        p.get_by_role_and_label(egui::accesskit::Role::TextInput, name)
            .click();
        p.step();
        p.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        p.step();
        p.event(egui::Event::Text(text.into()));
        p.step();
    };
    fill(&mut p, "Name", "Archive");
    fill(&mut p, "Host or IP address", "127.0.0.1");
    fill(&mut p, "Port", "0");
    fill(&mut p, "AE title", "ARCHIVE");
    p.get_by_label("Test connection").click();
    p.run_steps(2);
    p.get_by_label("A port is a number from 1 to 65535.");
    fill(&mut p, "Port", &there.port.to_string());
    p.get_by_label("Test connection").click();
    p.step();
    until(&mut p, "test", |a| desk(a).nodes.test == Test::Done(Ok(())));
    p.get_by_label("The node answers.");
    p.get_by_label("not encrypted");
    p.get_by_label("Save node").click();
    p.step();
    until(&mut p, "stored", |a| {
        desk(a).common.nodes.len() == 1 && desk(a).nodes.settled()
    });
    let stored = desk(app(&mut p)).common.nodes[0].config.clone();
    let mut wanted = node("Archive", there.port);
    wanted.ae_title = "ARCHIVE".into();
    assert_eq!(stored, wanted);

    // The outcome of the test is gone when something else is in the fields.
    fill(&mut p, "Port", &free_port().to_string());
    assert_eq!(desk(app(&mut p)).nodes.test, Test::Not);
    p.get_by_label("Test connection").click();
    p.step();
    let failed = Test::Done(Err(Reason::CannotConnect));
    until(&mut p, "test", |a| desk(a).nodes.test == failed);
    p.get_by_label_contains("no connection to the node");

    // Nothing is removed without a question.
    p.get_by_label("Remove node").click();
    p.run_steps(2);
    p.get_by_label_contains("Its routing rules and send jobs are removed");
    assert_eq!(desk(app(&mut p)).common.nodes.len(), 1);
    p.get_by_label("Remove it").click();
    p.step();
    until(&mut p, "removed", |a| desk(a).common.nodes.is_empty());
}

#[test]
fn nodes_answer_each_for_itself() {
    let folder = tempfile::tempdir().unwrap();
    let good = archive(Manner::Good);
    let rejects = archive(Manner::Rejects);
    let cut = archive(Manner::CutsOff(1));
    let nodes = [
        node("good", good.port),
        node("rejects", rejects.port),
        node("cut", cut.port),
        node("nobody", free_port()),
    ];
    let mut p = program(folder.path(), &nodes);
    tab(&mut p, QUERY);

    // Without a condition nothing goes out before the user agrees.
    p.get_by_label("Search").click();
    p.run_steps(3);
    p.get_by_label_contains("asks for every study of 4 nodes");
    assert!(good.asked.lock().unwrap().is_empty());
    p.get_by_label("Search everything").click();
    p.run_steps(2);
    searched(&mut p);
    let end = |p: &mut Program, name: &str| {
        let node = id(p, name);
        let ended = desk(app(p)).query.ended(node).expect("ended");
        (ended.rows, ended.end)
    };
    assert_eq!(end(&mut p, "good"), (3, QueryEnd::Complete));
    let refused = QueryEnd::Failed(Reason::CallingAeRefused);
    assert_eq!(end(&mut p, "rejects"), (0, refused));
    let (rows, ended) = end(&mut p, "cut");
    assert!(
        rows <= 1 && matches!(ended, QueryEnd::Failed(_)),
        "{ended:?}"
    );
    let nobody = QueryEnd::Failed(Reason::CannotConnect);
    assert_eq!(end(&mut p, "nobody"), (0, nobody));
    p.get_by_label_contains("rejects: the node does not know our AE title");
    p.get_by_label_contains("nobody: no connection to the node");
    assert!(p.query_all_by_label_contains("Example, Remote2010").count() > 0);

    // What was typed arrives there, and the rows are those of the new search only.
    with_desk(&mut p, |d, _| {
        d.query.form.id = "EX-2011".into();
        d.query.form.name = "Example".into();
        d.query.form.from = "2026-06-01".into();
        d.query.form.modalities = "mr".into();
    });
    p.get_by_label("Search").click();
    p.run_steps(2);
    searched(&mut p);
    let asked = good.asked.lock().unwrap().last().unwrap().clone();
    let of = |tag| asked.get(&tag).cloned().unwrap_or_default();
    assert_eq!(of((0x10, 0x20)), "EX-2011");
    assert_eq!(of((0x10, 0x10)), "Example*");
    assert_eq!(of((0x08, 0x20)), "20260601-");
    assert_eq!(of((0x08, 0x61)), "MR");
    let rows = &desk(app(&mut p)).query.rows;
    assert!(rows.iter().all(|r| r.study.patient_id == "EX-2011"));

    // A node that is not chosen is not asked.
    let before = good.asked.lock().unwrap().len();
    p.get_by_label("good").click();
    p.run_steps(2);
    search(&mut p, false);
    searched(&mut p);
    assert_eq!(good.asked.lock().unwrap().len(), before);
}

/// Nothing goes over the edge, and what follows comes right below.
#[test]
fn the_conditions_fit_into_a_narrow_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    tab(&mut p, QUERY);
    p.get_by_label("More conditions").click();
    p.run_steps(8);
    for wide in [1600.0, 1000.0, 700.0] {
        p.set_size(egui::vec2(wide, 800.0));
        p.run_steps(8);
        let mut bottom = 0.0_f32;
        for name in [
            "To",
            "30 days",
            "Any date",
            "Results per node",
            "Born",
            "Its value",
        ] {
            for found in p.get_all_by_label(name) {
                let rect = found.rect();
                assert!(rect.right() <= wide, "{name} at {wide}: {rect:?}");
                bottom = bottom.max(rect.bottom());
            }
        }
        let search = p.get_by_label("Search").rect().top();
        assert!(
            bottom < 330.0 && search < bottom + 130.0,
            "{bottom} {search}"
        );
    }
}

fn type_in(p: &mut Program, field: &str, text: &str) {
    p.get_by_label(field).focus();
    p.step();
    p.get_by_label(field).type_text(text);
    p.run_steps(2);
}

#[test]
fn a_node_that_ignores_a_condition_is_told_and_searches_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let (one, two) = (archive(Manner::Good), archive(Manner::Good));
    let nodes = [node("one", one.port), node("two", two.port)];
    let mut p = program(folder.path(), &nodes);
    tab(&mut p, QUERY);
    p.get_by_label("More conditions").click();
    p.run_steps(8);
    type_in(&mut p, "Institution", "clinic");
    p.run_steps(2);
    p.get_by_label("two").click();
    p.run_steps(2);
    with_desk(&mut p, |d, _| {
        d.query.form.id = "EX-2011".into();
        d.query.form.last_days(7);
    });
    p.run_steps(2);
    p.get_by_label("More conditions (1)");
    p.get_by_label("Search").click();
    p.run_steps(2);
    searched(&mut p);
    let asked = one.asked.lock().unwrap().last().unwrap().clone();
    assert_eq!(asked[&(0x08, 0x80)], "*clinic*");
    p.get_by_label_contains("not all checked for: institution");
    select(&mut p, "EX-2011");
    p.get_by_label("The node does not say that it meets: institution");

    p.get_by_label("Saved searches").click();
    p.run_steps(3);
    p.get_by_label("Save this search…").click();
    p.run_steps(3);
    type_in(&mut p, "Name of the saved search", "Week");
    p.get_by_label("Always ask the nodes that are chosen now")
        .click();
    p.run_steps(3);
    p.get_by_label("Save").click();
    p.run_steps(2);
    until(&mut p, "saved", |a| desk(a).common.saved.len() == 1);

    // Everything is as it was, also the nodes.
    let before = desk(app(&mut p)).query.form.clone();
    p.get_by_label("Clear").click();
    p.run_steps(2);
    p.get_by_label("two").click();
    p.run_steps(2);
    p.get_by_label("Saved searches").click();
    p.run_steps(3);
    p.get_by_label("Week").click();
    p.run_steps(3);
    assert!(desk(app(&mut p)).query.form == before);
    let first = id(&mut p, "one");
    let chosen = with_desk(&mut p, |d, cx| d.query.nodes(&d.common, cx));
    assert_eq!(chosen, [first]);
    let count = one.asked.lock().unwrap().len();

    // Taken away only after a question.
    p.get_by_label("Saved searches").click();
    p.run_steps(3);
    p.get_by_label("Remove").click();
    p.run_steps(3);
    let buttons = p.get_all_by_label("Week").collect::<Vec<_>>();
    buttons.last().unwrap().click();
    p.run_steps(3);
    p.get_by_label("Remove the saved search “Week”?");
    assert_eq!(desk(app(&mut p)).common.saved.len(), 1);
    p.get_by_label("Remove it").click();
    p.run_steps(2);
    until(&mut p, "removed", |a| desk(a).common.saved.is_empty());
    assert_eq!(one.asked.lock().unwrap().len(), count);
}

#[test]
fn a_slow_search_can_be_cancelled() {
    let folder = tempfile::tempdir().unwrap();
    let slow = archive(Manner::Slow(Duration::from_millis(700)));
    let mut p = program(folder.path(), &[node("slow", slow.port)]);
    tab(&mut p, QUERY);
    search(&mut p, true);
    until(&mut p, "first row", |a| !desk(a).query.rows.is_empty());
    assert!(desk(app(&mut p)).query.is_running());
    p.get_by_label("Cancel search").click();
    p.run_steps(2);
    searched(&mut p);
    let node = id(&mut p, "slow");
    let ended = desk(app(&mut p)).query.ended(node).unwrap();
    assert_eq!(ended.end, QueryEnd::Cancelled);
    assert!(desk(app(&mut p)).query.rows.len() < 3);
}

#[test]
fn several_studies_are_fetched_together() {
    const NONE: egui::Modifiers = egui::Modifiers::NONE;
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", there.port)]);
    tab(&mut p, QUERY);
    // Nothing takes room for a study while there is none.
    let query = "Select a study to retrieve it or to see its series";
    assert!(p.query_by_label_contains(query).is_none());
    search(&mut p, true);
    searched(&mut p);
    p.run_steps(2);
    let ids: Vec<String> = {
        let rows = &desk(app(&mut p)).query.rows;
        rows.iter().map(|r| r.study.patient_id.clone()).collect()
    };
    assert_eq!(ids.len(), 3);
    let marked = |p: &mut Program| -> Vec<String> {
        let rows = desk(app(p)).query.marked();
        rows.map(|r| r.study.patient_id.clone()).collect()
    };
    let click = |p: &mut Program, id: &str, held: egui::Modifiers| {
        p.get_by_label_contains(id).click_modifiers(held);
        p.run_steps(2);
    };
    let place = |p: &Program, id: &str| p.get_by_label_contains(id).rect();
    let before = place(&p, &ids[2]);
    click(&mut p, &ids[0], NONE);
    // A second click would meet the same row.
    assert_eq!(place(&p, &ids[2]), before);
    click(&mut p, &ids[2], egui::Modifiers::SHIFT);
    assert_eq!(marked(&mut p), ids);
    p.get_by_label("Retrieve 3 studies");
    click(&mut p, &ids[1], egui::Modifiers::COMMAND);
    assert_eq!(marked(&mut p), [ids[0].clone(), ids[2].clone()]);
    p.get_by_label("2 studies selected");
    p.get_by_label("Retrieve 2 studies").click();
    p.run_steps(3);
    until(&mut p, "both", |a| {
        let d = desk(a);
        let whole =
            |r: &&super::query::Row| r.study.local.is_some_and(|l| l.complete == Some(true));
        d.retrieves.active() == 0 && d.query.rows.iter().filter(whole).count() == 2
    });
    assert_eq!(desk(app(&mut p)).retrieves.list.len(), 2);
    // None was opened, and what is here is not fetched again.
    assert!(view(app(&mut p)).is_none());
    p.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    p.run_steps(2);
    assert_eq!(marked(&mut p), ids);
    p.get_by_label("Retrieve 1 study");
    p.key_press(egui::Key::Space);
    p.run_steps(3);
    let list = &desk(app(&mut p)).retrieves.list;
    assert_eq!(list.len(), 3);
    let third = desk(app(&mut p)).query.rows[1]
        .study
        .study_instance_uid
        .clone();
    let list = &desk(app(&mut p)).retrieves.list;
    assert_eq!(list[2].what.study_instance_uid, third);
    until(&mut p, "all", |a| desk(a).retrieves.active() == 0);
}

#[test]
fn a_patient_is_looked_for_after_the_nodes_were_named() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let nodes = [node("archive", there.port), node("other", free_port())];
    let mut p = program(folder.path(), &nodes);
    let other = id(&mut p, "other");
    app(&mut p).settings_mut().pacs.nodes_left_out = vec![other.0];
    let patient = |id: &str, name: &str, born: &str| viewer_pacs::PatientKey {
        name: name.into(),
        id: id.into(),
        birth_date: born.into(),
    };
    let ask = |p: &mut Program, patient: viewer_pacs::PatientKey| {
        app(p).request(Request::To(Kind::Pacs, Command::QueryPatient(patient)));
        p.run_steps(4);
    };
    let is_asked = |a: &App| desk(a).query.is_running() || !desk(a).query.rows.is_empty();
    // The same ID with another name: somebody else had it, or it was written wrong.
    ask(&mut p, patient("EX-2010", "Nobody^Else", "19010101"));
    assert!(!is_asked(app(&mut p)));
    p.get_by_label_contains("Ask archive for all studies of Nobody, Else");
    p.get_by_label("Ask archive").click();
    p.run_steps(3);
    searched(&mut p);
    p.run_steps(2);
    let query = &desk(app(&mut p)).query;
    assert!(query.rows.iter().all(|r| r.study.patient_id == "EX-2010"));
    assert_eq!(query.rows[0].doubts, ["another name", "another birth date"]);
    let real = viewer_pacs::PatientKey::of(&query.rows[0].study);
    select(&mut p, "EX-2010");
    p.run_steps(3);
    p.get_by_label_contains("Perhaps of another patient");

    // This node may be asked now, and what was found for the other one is gone.
    ask(&mut p, real);
    searched(&mut p);
    let query = &desk(app(&mut p)).query;
    assert!(!query.rows.is_empty() && query.rows.iter().all(|r| r.doubts.is_empty()));
    // One more node, and one more question.
    app(&mut p).settings_mut().pacs.nodes_left_out.clear();
    ask(&mut p, patient("EX-2010", "", ""));
    assert!(!is_asked(app(&mut p)));
    p.get_by_label("Ask 2 nodes");
    p.get_all_by_label("Cancel").next().unwrap().click();
    p.run_steps(3);
    assert!(!is_asked(app(&mut p)) && p.query_by_label("Ask 2 nodes").is_none());
    // Nobody can be found by a name alone, and nothing is asked.
    ask(&mut p, patient("", "Doe^Jane", ""));
    let query = &desk(app(&mut p)).query;
    assert!(query.problem().unwrap().contains("no ID"));
    assert!(!is_asked(app(&mut p)));
}

#[test]
fn the_list_asks_nodes_for_its_patient() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    let study = study_of(&mut p, "EX-2000");
    until(&mut p, "row", |a| a.browser.row(0).is_some());
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().id == study);
    app(&mut p).browser.select(place.unwrap(), study);
    p.run_steps(3);
    p.get_by_label("Actions").click();
    p.run_steps(3);
    p.get_by_label(crate::feature::QUERY_PATIENT).click();
    p.run_steps(4);
    let query = &desk(app(&mut p)).query;
    assert!(query.asks_patient && query.patient.as_ref().unwrap().id == "EX-2000");
    assert_eq!(query.form.id, "EX-2000");
    p.get_by_label("Ask Ward");
}

#[test]
fn a_node_does_not_get_all_retrieves_at_once() {
    let folder = tempfile::tempdir().unwrap();
    let slow = archive(Manner::Slow(Duration::from_millis(300)));
    let mut p = program(folder.path(), &[node("slow", slow.port)]);
    let to = id(&mut p, "slow");
    let what = |series: u32| viewer_pacs::RetrieveRequest {
        study_instance_uid: format!("1.2.3.{series}"),
        series_instance_uid: None,
        expected: None,
        patient: None,
    };
    with_desk(&mut p, |d, _| {
        for n in 0..9 {
            d.retrieves.start(&d.common, to, what(n), false);
        }
        let queued = |d: &Desk| {
            let list = d.retrieves.list.iter();
            list.filter(|r| r.state == RetrieveState::Queued).count()
        };
        assert_eq!(queued(d), 5);
        // One that somebody waits for does not stand in line, and one can leave it.
        d.retrieves.start(&d.common, to, what(8), true);
        assert_eq!(queued(d), 4);
        d.retrieves.list[7].cancel();
        assert_eq!(queued(d), 3);
        assert!(!d.retrieves.list[7].is_running());
    });
    until(&mut p, "all", |a| desk(a).retrieves.active() == 0);
}

#[test]
fn modalities_and_days_are_chosen_with_the_mouse() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    tab(&mut p, QUERY);
    p.get_by_label("Modalities").focus();
    p.step();
    p.get_by_label("Modalities").type_text("ecg");
    p.run_steps(2);
    for name in ["CT", "MR", "CT"] {
        p.get_by_role_and_label(egui::accesskit::Role::CheckBox, name)
            .click();
        p.run_steps(2);
    }
    p.get_by_label("More dates").click();
    p.run_steps(3);
    p.get_by_label("Yesterday").click();
    p.run_steps(2);
    let form = &desk(app(&mut p)).query.form;
    assert_eq!(form.modalities, "ECG, MR");
    let search = form.read(None).unwrap();
    assert_eq!(search.modalities, ["ECG", "MR"]);
    let day = chrono::Local::now().date_naive() - chrono::Days::new(1);
    let day = Some(day.format("%Y%m%d").to_string());
    assert_eq!((search.date_from, search.date_to), (day.clone(), day));
}

#[test]
fn a_study_is_fetched_and_opened() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", there.port)]);
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    select(&mut p, "EX-2010");
    p.get_by_label("Show series").click();
    p.run_steps(2);
    searched(&mut p);
    assert_eq!(desk(app(&mut p)).query.series.len(), 2);

    // One series, without opening it.
    p.get_by_label("Retrieve series 2").click();
    p.run_steps(2);
    until(&mut p, "series", |a| {
        let d = desk(a);
        let last = d.retrieves.list.last();
        last.is_some_and(|r| r.here.is_some() && !r.is_running())
    });
    let complete = RetrieveState::Ended(RetrieveEnd::Complete);
    let last = desk(app(&mut p)).retrieves.list.last().unwrap();
    assert_eq!(
        (last.state.clone(), last.counts.received),
        (complete.clone(), 4)
    );
    let marks = desk(app(&mut p)).query.series.iter();
    let marks: Vec<_> = marks.map(|s| s.local.map(|l| l.images)).collect();
    assert_eq!(marks, [None, Some(4)]);
    assert!(view(app(&mut p)).is_none());

    // All of it, and shown.
    p.get_by_label("Retrieve and open").click();
    p.run_steps(2);
    until(&mut p, "study", |a| {
        view(a).is_some_and(StudyView::settled) && desk(a).retrieves.active() == 0
    });
    let last = desk(app(&mut p)).retrieves.list.last().unwrap();
    assert_eq!((last.state.clone(), last.counts.received), (complete, 12));
    let study = study_of(&mut p, "EX-2010");
    assert_eq!(view(app(&mut p)).unwrap().study, study);
    until(&mut p, "mark", |a| {
        let rows = &desk(a).query.rows;
        let row = rows.iter().find(|r| r.study.patient_id == "EX-2010");
        row.unwrap().study.local.and_then(|l| l.complete) == Some(true)
    });
    until(&mut p, "list", |a| a.browser.total() == Some(3));

    // It is here now, so opening it asks nobody.
    let fetched = there.stored.load(std::sync::atomic::Ordering::Relaxed);
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).close_view(id);
    tab(&mut p, QUERY);
    p.get_by_label("Open").click();
    p.run_steps(3);
    until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
    assert_eq!(
        there.stored.load(std::sync::atomic::Ordering::Relaxed),
        fetched
    );

    // What is written down names no patient.
    // The tab of an open study has the name of the patient, this list does not.
    let id = view(app(&mut p)).unwrap().id;
    app(&mut p).close_view(id);
    p.run_steps(2);
    tab(&mut p, TRANSFERS);
    until(&mut p, "log", |a| desk(a).transfers.settled());
    let log = &desk(app(&mut p)).transfers.activity;
    assert!(log.iter().any(|a| a.kind == ActivityKind::Retrieve));
    let lines: Vec<_> = log
        .iter()
        .map(|a| format!("{a:?} {}", transfers::details(a)))
        .collect();
    for name in ["Example", "EX-", "2.25.", "archive 20"] {
        assert!(!lines.iter().any(|l| l.contains(name)), "{name}");
        let shown = p.query_all_by_label_contains(name).next();
        assert!(shown.is_none(), "{shown:?} {name}");
    }
}

#[test]
fn a_retrieve_that_ends_early_is_not_complete() {
    let folder = tempfile::tempdir().unwrap();
    let cut = archive(Manner::CutsOff(3));
    let slow = archive(Manner::Slow(Duration::from_millis(400)));
    let nodes = [node("cut", cut.port), node("slow", slow.port)];
    let mut p = program(folder.path(), &nodes);
    let what = |study: u32, expected| viewer_pacs::RetrieveRequest {
        study_instance_uid: format!("2.25.301794261948172.{study}"),
        series_instance_uid: None,
        expected: Some(expected),
        patient: None,
    };
    let (cut, slow) = (id(&mut p, "cut"), id(&mut p, "slow"));
    with_desk(&mut p, |d, _| {
        d.retrieves.start(&d.common, cut, what(2011, 5), false);
    });
    until(&mut p, "cut", |a| desk(a).retrieves.active() == 0);
    let last = &desk(app(&mut p)).retrieves.list[0];
    assert!(matches!(
        last.state,
        RetrieveState::Ended(RetrieveEnd::Failed(_))
    ));
    let (text, bad) = last.text();
    assert!(bad && text.contains("of 5 images are kept"), "{text}");

    with_desk(&mut p, |d, _| {
        d.retrieves.start(&d.common, slow, what(2010, 12), false);
        // The same again is not fetched twice.
        d.retrieves.start(&d.common, slow, what(2010, 12), false);
    });
    until(&mut p, "first image", |a| {
        desk(a).retrieves.list[1].counts.received > 0
    });
    assert_eq!(desk(app(&mut p)).retrieves.list.len(), 2);
    tab(&mut p, TRANSFERS);
    p.get_by_label("Cancel").click();
    p.run_steps(2);
    until(&mut p, "cancelled", |a| desk(a).retrieves.active() == 0);
    let last = &desk(app(&mut p)).retrieves.list[1];
    assert_eq!(last.state, RetrieveState::Ended(RetrieveEnd::Cancelled));
    assert!((1..12).contains(&last.counts.received));
}

#[test]
fn closing_during_a_retrieve_loses_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let slow = archive(Manner::Slow(Duration::from_millis(300)));
    let mut p = program(folder.path(), &[node("slow", slow.port)]);
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    select(&mut p, "EX-2010");
    p.get_by_label("Retrieve").click();
    p.run_steps(2);
    until(&mut p, "images", |a| {
        let list = &desk(a).retrieves.list;
        list.first().is_some_and(|r| r.counts.received >= 2)
    });
    let since = Instant::now();
    app(&mut p).close();
    assert!(
        since.elapsed() < Duration::from_secs(8),
        "{:?}",
        since.elapsed()
    );
    drop(p);
    let library = folder.path().join("library");
    can_be_opened_again(&library);
    let mut p = start(library, Vec::new());
    until(&mut p, "list", |a| a.browser.total() == Some(3));
    let study = study_of(&mut p, "EX-2010");
    let row = app(&mut p)
        .library()
        .unwrap()
        .study(study)
        .unwrap()
        .unwrap();
    assert!((2..12).contains(&row.image_count), "{}", row.image_count);
}

#[test]
fn studies_are_sent_after_the_node_and_their_number_were_named() {
    let folder = tempfile::tempdir().unwrap();
    let other = Other::start(None);
    let nodes = [other.node("Ward"), node("Nobody", free_port())];
    let mut p = program(folder.path(), &nodes);
    let studies = vec![study_of(&mut p, "EX-2000"), study_of(&mut p, "EX-2001")];
    let command = Command::SendStudies(studies);
    app(&mut p).request(Request::To(Kind::Pacs, command.clone()));
    p.run_steps(3);
    until(&mut p, "dialog", |a| {
        desk(a)
            .send
            .as_ref()
            .is_some_and(|s| s.found == Some((2, 8)))
    });
    // No node is chosen by itself when there are several.
    let disabled = |p: &Program| {
        let send = p.get_by_role_and_label(egui::accesskit::Role::Button, "Send 2 studies");
        send.accesskit_node().is_disabled()
    };
    assert!(disabled(&p));
    let ward = id(&mut p, "Ward");
    with_desk(&mut p, |d, _| d.send.as_mut().unwrap().node = Some(ward));
    // The dialog is centred with the size of the frame before.
    p.run_steps(4);
    p.get_by_label_contains("This connection is not encrypted");
    assert_eq!(other.images(), 0);
    assert!(desk(app(&mut p)).transfers.jobs.is_empty());
    p.get_by_label("Send 2 studies to Ward").click();
    p.run_steps(2);
    let sent = |a: &App| {
        let jobs = &desk(a).transfers.jobs;
        jobs.first().is_some_and(|j| j.counts.is_complete())
    };
    until(&mut p, "sent", sent);
    assert_eq!(other.images(), 8);
    assert!(desk(app(&mut p)).send.is_none());
    p.get_by_label_contains("8 of 8, Sent");

    // A node that is not there: the problem is shown, and nothing says "sent".
    let nobody = id(&mut p, "Nobody");
    app(&mut p).request(Request::To(Kind::Pacs, command));
    p.run_steps(3);
    until(&mut p, "dialog", |a| {
        desk(a).send.as_ref().is_some_and(|s| s.found.is_some())
    });
    with_desk(&mut p, |d, _| {
        let dialog = d.send.as_mut().unwrap();
        dialog.node = Some(nobody);
        dialog.send(&d.common);
    });
    until(&mut p, "problem", |a| {
        let jobs = &desk(a).transfers.jobs;
        jobs.len() == 2 && jobs[0].problem == Some(Reason::CannotConnect)
    });
    p.get_by_label_contains("Tries again at");
    let job = desk(app(&mut p)).transfers.jobs[0].id;
    with_desk(&mut p, |d, _| d.transfers.show_files(job, &d.common));
    until(&mut p, "files", |a| desk(a).transfers.files.len() == 8);
    p.get_by_label("Send the rest now").click();
    p.run_steps(2);
    p.get_by_label("Cancel job").click();
    p.run_steps(2);
    p.get_by_label("Cancel this job").click();
    p.run_steps(2);
    until(&mut p, "cancelled", |a| {
        desk(a).transfers.jobs[0].counts.cancelled == 8
    });
    p.get_by_label("Clear finished").click();
    p.run_steps(2);
    until(&mut p, "cleared", |a| desk(a).transfers.jobs.is_empty());
}

#[test]
fn dates_of_a_search_are_read_as_the_system_writes_them() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    crate::browser::WRITTEN.set(Some("dd.MM.yyyy"));
    tab(&mut p, QUERY);
    p.get_by_label("From").focus();
    p.step();
    p.get_by_label("From").type_text("01.02.2026");
    p.run_steps(2);
    p.get_by_label("From: 1 Feb 2026");
    let form = desk(app(&mut p)).query.form.read(None).unwrap();
    assert_eq!(form.date_from.as_deref(), Some("20260201"));
    crate::browser::WRITTEN.set(None);
}

/// Enter as it comes again and again while it is held.
fn hold_enter(p: &mut Program) {
    for _ in 0..3 {
        p.event(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::NONE,
        });
        p.run_steps(2);
    }
}

#[test]
fn the_node_that_was_used_last_is_offered_again() {
    let folder = tempfile::tempdir().unwrap();
    let other = Other::start(None);
    let nodes = [
        other.node("Ward"),
        node("Archive", free_port()),
        node("Clinic", free_port()),
    ];
    let mut p = program(folder.path(), &nodes);
    let ward = id(&mut p, "Ward");
    let study = study_of(&mut p, "EX-2000");
    let command = Command::SendStudies(vec![study]);
    let chosen = |p: &mut Program| {
        // The dialog is as high as what it says about the node.
        p.run_steps(4);
        let node = desk(app(p)).send.as_ref().unwrap().node;
        p.get_by_label("Cancel").click();
        p.run_steps(2);
        assert!(desk(app(p)).send.is_none());
        node
    };

    // A node that was only looked at is not remembered.
    dialog(&mut p, command.clone());
    with_desk(&mut p, |d, _| d.send.as_mut().unwrap().node = Some(ward));
    assert_eq!(chosen(&mut p), Some(ward));
    dialog(&mut p, command.clone());
    assert_eq!(chosen(&mut p), None);

    dialog(&mut p, command.clone());
    with_desk(&mut p, |d, _| d.send.as_mut().unwrap().node = Some(ward));
    p.run_steps(4);
    p.get_by_label("Send 1 study to Ward").click();
    p.run_steps(2);
    let sent = |a: &App| {
        let jobs = &desk(a).transfers.jobs;
        jobs.first().is_some_and(|j| j.counts.is_complete())
    };
    until(&mut p, "sent", sent);
    app(&mut p).close();
    drop(p);

    // After a new start, too. The dialog names it, and opening it sends nothing.
    let mut p = start(folder.path().join("library"), Vec::new());
    until(&mut p, "nodes", |a| {
        a.library_open() && desk(a).common.nodes.len() == 3
    });
    dialog(&mut p, command.clone());
    p.get_by_label("Send 1 study to Ward");
    p.get_by_label("This node was used last.");
    hold_enter(&mut p);
    // Not even when the button has the keys.
    p.get_by_label("Send 1 study to Ward").focus();
    p.run_steps(2);
    hold_enter(&mut p);
    let a = app(&mut p);
    assert!(desk(a).send.as_ref().is_some_and(|s| !s.busy));
    assert_eq!(desk(a).transfers.jobs.len(), 1);
    assert_eq!(chosen(&mut p), Some(ward));

    // Under another address, port or AE title it may be another one, and nobody is chosen.
    let was = {
        let nodes = &desk(app(&mut p)).common.nodes;
        nodes.iter().find(|n| n.id == ward).unwrap().config.clone()
    };
    let set = |p: &mut Program, config: &NodeConfig| {
        let config = config.clone();
        with_desk(p, |d, _| {
            d.common.link.ask(move |service, post| {
                service.update_node(ward, &config).unwrap();
                post.send(Answer::Nodes(service.nodes().unwrap()));
            });
        });
        p.run_steps(3);
    };
    let changes: [fn(&mut NodeConfig); 4] = [
        |c| c.host = "127.0.0.2".into(),
        |c| c.port += 1,
        |c| c.ae_title = "ELSEWHERE".into(),
        |c| c.for_send = false,
    ];
    for (n, change) in changes.iter().enumerate() {
        let mut config = was.clone();
        change(&mut config);
        set(&mut p, &config);
        until(&mut p, "changed", |a| {
            let nodes = &desk(a).common.nodes;
            nodes.iter().any(|n| n.id == ward && n.config == config)
        });
        dialog(&mut p, command.clone());
        assert_eq!(chosen(&mut p), None, "change {n}");
    }
    set(&mut p, &was);
    until(&mut p, "as before", |a| {
        let nodes = &desk(a).common.nodes;
        nodes.iter().any(|n| n.id == ward && n.config == was)
    });
    dialog(&mut p, command.clone());
    assert_eq!(chosen(&mut p), Some(ward));

    // Without it nobody takes its place, even when only one is left.
    let clinic = id(&mut p, "Clinic");
    with_desk(&mut p, |d, _| {
        d.common.link.ask(move |service, post| {
            service.remove_node(ward).unwrap();
            service.remove_node(clinic).unwrap();
            post.send(Answer::Nodes(service.nodes().unwrap()));
        });
    });
    until(&mut p, "removed", |a| desk(a).common.nodes.len() == 1);
    dialog(&mut p, command);
    assert_eq!(chosen(&mut p), None);
}

#[test]
fn keys_do_not_go_to_the_list_behind_the_dialog() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    let study = study_of(&mut p, "EX-2000");
    p.get_by_label_contains("EX-2000").click();
    p.run_steps(2);
    dialog(&mut p, Command::SendStudies(vec![study]));
    p.key_press(egui::Key::Enter);
    p.key_press(egui::Key::Delete);
    p.run_steps(3);
    assert!(view(app(&mut p)).is_none() && !app(&mut p).browser.asks());
    assert!(desk(app(&mut p)).transfers.jobs.is_empty());
}

#[test]
fn closing_during_a_send_goes_on_with_it_the_next_time() {
    let folder = tempfile::tempdir().unwrap();
    // It accepts the connection and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let mut p = program(folder.path(), &[node("silent", port)]);
    let study = study_of(&mut p, "EX-2000");
    app(&mut p).request(Request::To(Kind::Pacs, Command::SendStudies(vec![study])));
    p.run_steps(3);
    until(&mut p, "dialog", |a| {
        desk(a)
            .send
            .as_ref()
            .is_some_and(|s| s.found == Some((1, 6)))
    });
    // The only node is chosen.
    p.get_by_label("Send 1 study to silent").click();
    p.run_steps(2);
    let _connection = silent.accept().unwrap();
    until(&mut p, "job", |a| desk(a).transfers.jobs.len() == 1);
    let since = Instant::now();
    app(&mut p).close();
    assert!(
        since.elapsed() < Duration::from_secs(8),
        "{:?}",
        since.elapsed()
    );
    drop(p);
    drop((_connection, silent));

    let library = folder.path().join("library");
    can_be_opened_again(&library);
    let mut p = start(library, Vec::new());
    until(&mut p, "job", |a| {
        a.library_open()
            && desk(a)
                .transfers
                .jobs
                .first()
                .is_some_and(|j| j.counts.total() == 6)
    });
    let job = &desk(app(&mut p)).transfers.jobs[0];
    assert_eq!((job.counts.sent, job.counts.waiting), (0, 6));
}

#[test]
fn a_wrong_certificate_is_refused_and_a_right_one_works() {
    let folder = tempfile::tempdir().unwrap();
    let pem = folder.path().join("pem");
    std::fs::create_dir(&pem).unwrap();
    let save = |name: &str, text: &str| {
        let path = pem.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let trusted = save("trusted.pem", include_str!("pem/trusted.pem"));
    let wrong = save("other.pem", include_str!("pem/other.pem"));
    let other = Other::start(Some(ListenerTls {
        identity: TlsIdentity {
            certificate: save("server.pem", include_str!("pem/server.pem")),
            key: save("server-key.pem", include_str!("pem/server-key.pem")),
        },
        client_roots: None,
    }));
    let mut secure = other.node("Ward");
    secure.tls = Some(NodeTls {
        roots: Some(wrong),
        ..NodeTls::default()
    });
    let mut p = program(folder.path(), &[secure]);
    tab(&mut p, SETTINGS);
    with_desk(&mut p, |d, _| {
        let node = d.common.nodes[0].clone();
        d.nodes.edit(Some(&node));
    });
    p.step();
    assert!(p.query_by_label("not encrypted").is_none());
    let test = |p: &mut Program, wanted: Result<(), Reason>| {
        with_desk(p, |d, _| d.nodes.try_connection(&d.common));
        until(p, "test", |a| matches!(desk(a).nodes.test, Test::Done(_)));
        assert_eq!(desk(app(p)).nodes.test, Test::Done(wanted));
    };
    test(&mut p, Err(Reason::CertificateRefused));
    p.get_by_label_contains("Check the file with trusted certificates");
    with_desk(&mut p, |d, _| d.nodes.form.roots = "missing.pem".into());
    test(&mut p, Err(Reason::TlsFiles));
    let path = trusted.to_string_lossy().into_owned();
    with_desk(&mut p, |d, _| d.nodes.form.roots = path);
    test(&mut p, Ok(()));

    // Without encryption nothing comes through either.
    with_desk(&mut p, |d, _| d.nodes.form.encrypted = false);
    with_desk(&mut p, |d, _| d.nodes.try_connection(&d.common));
    until(&mut p, "test", |a| {
        matches!(desk(a).nodes.test, Test::Done(_))
    });
    assert!(matches!(desk(app(&mut p)).nodes.test, Test::Done(Err(_))));
}

#[test]
fn the_listener_is_off_and_opens_to_others_only_after_a_question() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    assert_eq!(desk(app(&mut p)).common.listener, ListenerState::Off);
    assert!(!desk(app(&mut p)).common.settings.listener.enabled);
    tab(&mut p, SETTINGS);
    p.get_by_label("Off. Nobody can send images to this viewer or search it.");

    // A port that another program uses.
    let used = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = used.local_addr().unwrap().port();
    let fill = |p: &mut Program, change: &dyn Fn(&mut ListenerForm)| {
        with_desk(p, |d, _| change(d.nodes.listener.as_mut().unwrap()));
        p.step();
    };
    fill(&mut p, &|l| {
        l.enabled = true;
        l.port = port.to_string();
    });
    p.get_by_label_contains(&format!("listens on 127.0.0.1, port {port}. Only programs"));
    p.get_by_label("Save settings of this viewer").click();
    p.run_steps(2);
    until(&mut p, "failure", |a| {
        desk(a).common.listener == ListenerState::Failed(Reason::CannotListen)
    });
    p.get_by_label("The listener does not work");

    let port = free_port();
    fill(&mut p, &|l| l.port = port.to_string());
    p.get_by_label("Save settings of this viewer").click();
    p.run_steps(2);
    let runs = |a: &App| matches!(desk(a).common.listener, ListenerState::Running { .. });
    until(&mut p, "listener", runs);
    p.get_by_label(&format!("Listening on port {port}"));

    // Others could reach it: the text names address and port, and nothing happens yet.
    fill(&mut p, &|l| l.reach = Reach::Everywhere);
    p.get_by_label("Save settings of this viewer").click();
    p.run_steps(2);
    p.get_by_label_contains("Open this computer to the network?");
    let asked = desk(app(&mut p)).nodes.asks.clone().unwrap();
    assert!(asked.contains(&format!("port {port}")));
    assert!(asked.contains("Others on the network can send images to it"));
    p.run_steps(3);
    let is_here = |p: &mut Program| {
        let d = desk(app(p));
        d.common.settings.listener.address.is_loopback()
    };
    assert!(is_here(&mut p));
    // Another change takes the question away, and so does "Cancel".
    fill(&mut p, &|l| l.callers = "CT1".into());
    p.get_by_label("Save settings of this viewer").click();
    // The page goes to the question in the frame after it.
    p.run_steps(3);
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(desk(app(&mut p)).nodes.asks.is_none() && is_here(&mut p));

    // An image from outside is in the list soon after. Only loopback is used here.
    p.get_by_label("Undo").click();
    p.run_steps(2);
    let sender = tempfile::tempdir().unwrap();
    let library = Library::open(sender.path().join("library")).unwrap();
    let data = sender.path().join("data");
    std::fs::create_dir(&data).unwrap();
    for (name, bytes) in make_test_data::pacs::archive() {
        std::fs::write(data.join(name), bytes).unwrap();
    }
    library
        .import(vec![data], viewer_library::ImportOptions::default())
        .unwrap()
        .wait();
    let service = PacsService::open(library.clone()).unwrap();
    let mut config = node("viewer", port);
    config.ae_title = "VIEWER".into();
    let to = service.add_node(&config).unwrap();
    for row in library.studies(&StudyQuery::default()).unwrap().rows {
        service
            .send_study(row.id, to, viewer_pacs::Schedule::Now)
            .unwrap();
    }
    until(&mut p, "received", |a| a.browser.total() == Some(5));
    until(&mut p, "all images", |a| {
        let rows = (0..5).filter_map(|i| a.browser.row(i));
        rows.map(|r| r.image_count).sum::<u32>() == 8 + 20
    });
    service.shutdown();
}

#[test]
fn copies_are_only_finished_after_a_look() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    let study = study_of(&mut p, "EX-2001");
    app(&mut p).request(Request::To(Kind::Pacs, Command::SendStudies(vec![study])));
    p.run_steps(3);
    p.get_by_label("De-identified copies…").click();
    p.run_steps(4);
    // Said before anything is written.
    p.get_by_label("Not removed");
    p.get_by_label_contains("with any text burned into them");
    p.get_by_label("Make the copies").click();
    p.run_steps(2);
    p.get_by_label("Choose a folder.");
    let library = folder.path().join("library");
    let pick = |p: &mut Program, purpose, path: &Path| {
        with_desk(p, |d, _| {
            d.common
                .post
                .send(Answer::Picked(purpose, Some(path.into())));
        });
        p.run_steps(2);
    };
    pick(&mut p, Purpose::ExportFolder, &library);
    let start = |p: &mut Program| {
        p.get_by_label("Make the copies").click();
        p.run_steps(2);
        until(p, "export", |a| desk(a).export.settled());
    };
    start(&mut p);
    p.get_by_label("Nothing was exported.");
    p.get_by_label_contains("This folder belongs to the library");
    p.get_by_label("Make other copies").click();
    p.run_steps(2);

    let out = folder.path().join("out");
    std::fs::create_dir(&out).unwrap();
    pick(&mut p, Purpose::ExportFolder, &out);
    // The link to the patients is not written unless asked for, and then with a warning.
    assert!(!desk(app(&mut p)).export.link);
    let link = |p: &mut Program| {
        let name = "Also write a file that links the copies to the patients";
        p.get_by_label(name).scroll_to_me();
        p.run_steps(20);
        p.get_by_label(name).click();
        // The warning comes into sight by itself.
        p.run_steps(20);
    };
    link(&mut p);
    p.get_by_label_contains("This file undoes the de-identification");
    link(&mut p);
    start(&mut p);
    p.get_by_label_contains("Not finished yet");
    p.get_by_label_contains("study001/series001/00001.dcm");
    let finish = p.get_by_label("Finish the export");
    assert!(finish.accesskit_node().is_disabled());
    p.get_by_label_contains("I have looked at these files")
        .click();
    p.run_steps(2);
    p.get_by_label("Finish the export").click();
    p.run_steps(2);
    until(&mut p, "finished", |a| desk(a).export.finished.is_some());
    p.get_by_label("The export is finished.");
    p.get_by_label_contains("Text that is burned into the pixels is not removed");
    let names: Vec<_> = std::fs::read_dir(&out).unwrap().collect();
    assert_eq!(names.len(), 1);
}

#[test]
fn copies_get_names_of_the_user_and_come_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    p.set_size(egui::vec2(1400.0, 1600.0));
    let studies = ["EX-2000", "EX-2001"].map(|id| study_of(&mut p, id));
    let before = app(&mut p).library().unwrap().studies(&Default::default());
    let before = before.unwrap().total;
    let command = Command::Anonymize(studies.to_vec());
    app(&mut p).request(Request::To(Kind::Pacs, command));
    p.run_steps(3);
    p.get_by_label("Give the patients names and IDs of your choice")
        .click();
    p.run_steps(2);
    until(&mut p, "patients", |a| desk(a).export.settled());
    p.run_steps(2);
    for n in 1..=2 {
        p.get_by_label(&format!("New ID of patient {n}"));
    }
    // The same patient, so refused before anything is written.
    with_desk(&mut p, |d, _| {
        d.export.names.patients[1].id = "EX-2000".into()
    });
    let out = folder.path().join("out");
    std::fs::create_dir(&out).unwrap();
    with_desk(&mut p, |d, _| d.export.picked(Purpose::ExportFolder, &out));
    p.run_steps(2);
    p.get_by_label("Make the copies").click();
    p.run_steps(2);
    p.get_by_label_contains("Line 2: this is the name or ID of a patient");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);

    p.get_by_label("Number them").click();
    p.get_by_label("Import the copies into the library afterwards")
        .click();
    p.run_steps(2);
    p.get_by_label("Make the copies").click();
    p.run_steps(2);
    until(&mut p, "export", |a| desk(a).export.settled());
    with_desk(&mut p, |d, cx| {
        assert!(!d.export.may_finish());
        d.export.looked = true;
        d.export.finish(&d.common, cx);
    });
    let found = |a: &App| {
        let all = a.library().unwrap().studies(&Default::default()).unwrap();
        let mine = all
            .rows
            .iter()
            .filter(|r| r.patient_id.starts_with("Case "));
        (all.total, mine.count())
    };
    until(&mut p, "import", |a| found(a) == (before + 2, 2));
}

#[test]
fn choices_for_copies_are_kept_by_name() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    let study = study_of(&mut p, "EX-2000");
    app(&mut p).request(Request::To(Kind::Pacs, Command::Anonymize(vec![study])));
    p.run_steps(4);
    p.get_by_label("Age, sex, size and weight").click();
    p.run_steps(2);
    p.get_by_label("Name of the choices").focus();
    p.run_steps(2);
    p.event(egui::Event::Text("Trial".into()));
    p.run_steps(2);
    p.get_by_label("Save these choices").click();
    p.run_steps(2);
    assert_eq!(app(&mut p).settings_mut().pacs.copies[0].name, "Trial");
    for (choice, kept) in [("The basic profile", false), ("Trial", true)] {
        p.get_by_label("Saved choices").click();
        p.run_steps(3);
        p.get_by_label(choice).click();
        p.run_steps(3);
        let export = &desk(app(&mut p)).export;
        assert_eq!(export.profile.retain_patient_characteristics, kept);
    }
}

#[test]
fn without_the_service_the_viewer_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    let library = folder.path().join("library");
    drop(Library::open(&library).unwrap());
    let database = library.join("pacs.sqlite");
    std::fs::create_dir(&database).unwrap();
    let mut p = start(library, Vec::new());
    until(&mut p, "library", |a| {
        a.library_open() && a.features.pacs.why_not().is_some()
    });
    p.get_by_label("PACS is not available");
    let send = Command::SendStudies(vec![StudyId(1)]);
    app(&mut p).request(Request::To(Kind::Pacs, send));
    p.run_steps(2);
    assert!(
        app(&mut p)
            .trouble
            .take()
            .unwrap()
            .contains("Nothing can be sent")
    );
    tab(&mut p, QUERY);
    p.get_by_label_contains("Query, retrieve and send are not available");
    std::fs::remove_dir(&database).unwrap();
    until(&mut p, "end", |a| desk(a).common.link.ended());
    p.get_by_label("Try again").click();
    p.run_steps(2);
    until(&mut p, "service", |a| desk(a).is_open());
    p.get_by_label("Search");
}

#[test]
fn nothing_is_drawn_again_while_nothing_changes() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", there.port)]);
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    for t in [QUERY, TRANSFERS, SETTINGS, EXPORT] {
        tab(&mut p, t);
        until(&mut p, "tab", |a| desk(a).settled());
        // Animations and the last answers.
        let frames = |p: &mut Program| {
            let (since, mut frames) = (Instant::now(), 0);
            while since.elapsed() < Duration::from_millis(1500) {
                if p.ctx.has_requested_repaint() {
                    p.step();
                    frames += 1;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            frames
        };
        frames(&mut p);
        assert_eq!(frames(&mut p), 0, "tab {t}");
    }
}

#[test]
fn studies_are_sent_from_the_study_list() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    let study = study_of(&mut p, "EX-2000");
    until(&mut p, "row", |a| a.browser.row(0).is_some());
    let place = (0..3).find(|i| app(&mut p).browser.row(*i).unwrap().id == study);
    app(&mut p).browser.select(place.unwrap(), study);
    p.run_steps(3);
    for text in ["Actions", "Send or de-identify…"] {
        p.get_by_label(text).click();
        p.run_steps(3);
    }
    until(&mut p, "dialog", |a| {
        let send = desk(a).send.as_ref();
        send.is_some_and(|s| s.found == Some((1, 6)))
    });
}

#[test]
fn only_the_selected_series_are_sent() {
    let folder = tempfile::tempdir().unwrap();
    let other = Other::start(None);
    let mut p = program(folder.path(), &[other.node("Ward")]);
    let library = app(&mut p).library().unwrap().clone();
    let studies = library.studies(&StudyQuery::default()).unwrap().rows;
    let study = studies.iter().find(|s| s.series_count > 1).unwrap().id;
    let all = library.series(study).unwrap();
    let place = (0..studies.len() as u32).find(|i| {
        let row = app(&mut p).browser.row(*i);
        row.unwrap().id == study
    });
    app(&mut p)
        .browser
        .select_series(place.unwrap(), study, all[0].id, false);
    p.run_steps(3);
    until(&mut p, "series", |a| a.browser.idle());
    // The button of the toolbar is about the line that is selected, too.
    p.get_all_by_label("Actions").next().unwrap().click();
    p.run_steps(3);
    p.get_by_label("Selected series").click();
    p.run_steps(3);
    p.get_by_label("Send series…").click();
    p.run_steps(3);
    let files = u64::from(all[0].image_count);
    until(&mut p, "dialog", |a| {
        let send = desk(a).send.as_ref();
        send.is_some_and(|s| s.found == Some((1, files)) && s.contents.is_some())
    });
    p.run_steps(4);
    p.get_by_label("Only these series are sent, and not the rest of the study.");
    assert_eq!(other.images(), 0);
    p.get_by_label("Send 1 series to Ward").click();
    p.run_steps(2);
    until(&mut p, "sent", |a| {
        let jobs = &desk(a).transfers.jobs;
        jobs.first().is_some_and(|j| j.counts.is_complete())
    });
    assert_eq!(u64::from(other.images()), files);
    // It is the one that was used last, like after sending studies.
    let last = app(&mut p).settings_mut().pacs.last_sent.clone();
    assert_eq!(last.unwrap().port, other.port);
}

#[test]
fn a_study_with_two_patients_is_told_before_it_is_sent() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("Ward", free_port())]);
    let studies = ["EX-2000", "EX-2001"].map(|n| study_of(&mut p, n));
    let library = app(&mut p).library().unwrap().clone();
    let mut told = |study| {
        app(&mut p).request(Request::To(Kind::Pacs, Command::SendStudies(vec![study])));
        p.run_steps(3);
        until(&mut p, "dialog", |a| {
            desk(a).send.as_ref().is_some_and(|s| s.found.is_some())
        });
        p.run_steps(2);
        let text = "each with its own patient and date";
        let told = p.query_by_label_contains(text).is_some();
        let found = desk(app(&mut p)).send.as_ref().unwrap().found;
        with_desk(&mut p, |d, _| d.send = None);
        (told, found.unwrap())
    };
    assert_eq!(told(studies[0]), (false, (1, 6)));
    library.merge_studies(studies[0], &[studies[1]]).unwrap();
    assert_eq!(told(studies[0]), (true, (1, 8)));
}

#[test]
fn an_open_listener_is_told_in_every_window() {
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    let study = study_of(&mut p, "EX-2000");
    let view = app(&mut p).open(study, None).unwrap();
    app(&mut p).tear_off(view);
    let state = |exposed| ListenerState::Running {
        address: "0.0.0.0:11112".parse().unwrap(),
        exposed,
    };
    p.run_steps(3);
    let late = |p: &mut Program| {
        with_desk(p, |d, _| {
            let listener = Some(ListenerState::Off);
            let changes = Changes {
                listener,
                ..Changes::default()
            };
            d.common.post.send(Answer::Changes(changes));
        });
    };
    // The state of the real listener may still be on its way.
    HOLD.set(true);
    with_desk(&mut p, |d, _| d.common.listener = state(true));
    late(&mut p);
    p.run_steps(3);
    let text = "Open to the network on port 11112";
    assert_eq!(p.query_all_by_label(text).count(), 2);
    with_desk(&mut p, |d, _| d.common.listener = state(false));
    p.run_steps(3);
    assert_eq!(p.query_all_by_label(text).count(), 0);
    p.get_by_label("Listening on port 11112");
    HOLD.set(false);
    p.run_steps(3);
    assert!(p.query_by_label("Listening on port 11112").is_none());
}

/// The patient of `make_test_data::network` with one study here, and others on the node.
fn patient(folder: &Path, port: u16) -> Program {
    let mut p = with_data(folder, 1, make_test_data::network::make);
    app(&mut p).report = None;
    until(&mut p, "service", |a| desk(a).is_open());
    with_desk(&mut p, |d, _| {
        let config = node("archive", port);
        d.common.link.ask(move |service, _| {
            service.add_node(&config).unwrap();
        });
        d.common.read_all();
    });
    until(&mut p, "node", |a| desk(a).common.nodes.len() == 1);
    p
}

fn archive_of_patient() -> Archive {
    let files = make_test_data::network::archive().into_iter();
    let files: Vec<_> = files.map(|f| f.1).collect();
    Archive::start(&files, Manner::Good)
}

#[test]
fn studies_on_other_nodes_are_beside_those_that_are_here() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive_of_patient();
    let mut p = patient(folder.path(), there.port);
    let study = study_of(&mut p, "EX-2100");
    let show = |p: &mut Program| {
        app(p).settings_mut().browser.view = crate::browser::View::Patients;
        app(p).browser.select(0, study);
        until(p, "page", |a| a.browser.page_row().is_some());
    };
    show(&mut p);
    std::thread::sleep(Duration::from_millis(700));
    p.run_steps(3);
    // Nobody is asked before a node was chosen for it.
    assert!(there.asked.lock().unwrap().is_empty());
    assert!(app(&mut p).features.pacs.distant().0.is_empty());

    let node = id(&mut p, "archive");
    app(&mut p).settings_mut().pacs.on_demand = vec![node.0];
    until(&mut p, "answer", |a| {
        a.features.pacs.distant().0.len() == 2 && desk(a).on_demand.settled()
    });
    let asked = there.asked.lock().unwrap().last().unwrap().clone();
    assert_eq!(
        asked.get(&(0x10, 0x20)).map(String::as_str),
        Some("EX-2100")
    );
    let distant = app(&mut p).features.pacs.distant().0;
    assert_eq!(distant[0].date, "20240115");
    assert!(distant[0].doubts.is_empty());
    assert_eq!(distant[1].doubts, ["another birth date"]);
    p.run_steps(3);
    p.get_by_label_contains("Jan 2024 CT archive, not here");
    p.get_by_label_contains("Mar 2025 MR archive, doubtful, not here")
        .click();
    p.run_steps(3);
    p.get_by_label_contains("Perhaps of another patient");
    p.get_by_label("Retrieve and open").click();
    p.run_steps(2);
    until(&mut p, "fetched", |a| {
        !desk(a).retrieves.list.is_empty() && desk(a).retrieves.active() == 0
    });
    until(&mut p, "opened", |a| {
        view(a).is_some_and(StudyView::settled)
    });
    // It is here now, but not one of the studies of this patient.
    let library = app(&mut p).library().unwrap().clone();
    let own = library.studies_of_patient(study).unwrap();
    assert_eq!(own.len(), 1);
    until(&mut p, "gone from the line", |a| {
        a.features.pacs.distant().0.len() == 1
    });
}

/// The library has a study of the node with another ID: it stays on the line, with the doubt,
/// and is fetched again only when somebody wants that.
#[test]
fn a_study_that_is_here_with_another_id_stays_on_the_line() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive_of_patient();
    let mut p = patient(folder.path(), there.port);
    let study = study_of(&mut p, "EX-2100");
    let has = |b: &[u8], text: &[u8]| b.windows(text.len()).any(|w| w == text);
    let library = app(&mut p).library().unwrap().clone();
    let mut paths = Vec::new();
    for (name, mut file) in make_test_data::network::archive() {
        if has(&file, b"20240115") {
            let at = file.windows(7).position(|w| w == b"EX-2100").unwrap();
            file[at..at + 7].copy_from_slice(b"QQ-9999");
            let path = folder.path().join(name.replace(['/', '\\'], "-"));
            std::fs::write(&path, file).unwrap();
            paths.push(path);
        }
    }
    assert!(!paths.is_empty());
    let job = library.import(paths, viewer_library::ImportOptions::default());
    assert_eq!(job.unwrap().wait().unwrap().failed, 0);

    let node = id(&mut p, "archive");
    app(&mut p).settings_mut().pacs.on_demand = vec![node.0];
    app(&mut p).settings_mut().browser.view = crate::browser::View::Patients;
    app(&mut p).browser.select(0, study);
    until(&mut p, "answer", |a| {
        a.features.pacs.distant().0.len() == 2 && desk(a).on_demand.settled()
    });
    let distant = app(&mut p).features.pacs.distant().0;
    assert!(distant[0].here);
    assert_eq!(
        distant[0].doubts,
        ["other data of the patient in the library"]
    );
    p.run_steps(3);
    p.get_by_label_contains("Jan 2024 CT archive, doubtful")
        .click();
    p.run_steps(3);
    p.get_by_label("The library has it, but perhaps for another patient.");
    p.get_by_label("Compare and open…").click();
    p.run_steps(2);
    until(&mut p, "question", |a| desk(a).doubt.is_some());
    p.run_steps(3);
    assert!(desk(app(&mut p)).retrieves.list.is_empty());
    p.get_by_label("QQ-9999");
    p.get_by_label("Retrieve again").click();
    p.run_steps(2);
    until(&mut p, "opened", |a| {
        view(a).is_some_and(StudyView::settled) && desk(a).retrieves.active() == 0
    });
    // Now there is one that surely is of this patient.
    let shown = view(app(&mut p)).unwrap().study;
    assert_eq!(library.study(shown).unwrap().unwrap().patient_id, "EX-2100");
    assert_eq!(app(&mut p).features.pacs.distant().0.len(), 1);
}

#[test]
fn a_search_repeats_and_fetches_what_is_new() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive_of_patient();
    let mut p = patient(folder.path(), there.port);
    tab(&mut p, AUTO);
    until(&mut p, "searches", |a| desk(a).auto.settled());
    p.get_by_label_contains("Nothing is searched by itself");
    p.get_by_label("New").click();
    p.run_steps(3);
    // Every study of a node again and again is refused.
    with_desk(&mut p, |d, _| {
        let form = d.auto.form.as_mut().unwrap();
        assert_eq!(form.nodes.len(), 1);
        assert!(!form.enabled && !form.retrieve);
        form.name = "New CT".into();
        form.days = None;
        d.auto.save(&d.common);
        assert!(d.auto.wrong().unwrap().contains("every study"));
        let form = d.auto.form.as_mut().unwrap();
        form.search.modalities = "CT".into();
        (form.enabled, form.retrieve) = (true, true);
        d.auto.save(&d.common);
    });
    until(&mut p, "stored", |a| {
        desk(a).auto.settled() && desk(a).auto.all.len() == 1
    });
    p.get_by_label("Search now").click();
    p.run_steps(2);
    let here = |a: &App| {
        let found = &desk(a).auto.all[0].state.found;
        let here = |f: &&viewer_pacs::AutoStudy| f.state == viewer_pacs::Found::Here;
        found.iter().filter(here).count()
    };
    until(&mut p, "fetched", |a| here(a) == 2);
    let library = app(&mut p).library().unwrap().clone();
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    assert_eq!(rows.len(), 3);
    p.run_steps(3);
    assert!(p.query_all_by_label_contains("Example, Somebody").count() > 0);
    with_desk(&mut p, |d, _| d.auto.pause(true, &d.common));
    until(&mut p, "paused", |a| desk(a).auto.paused);
    p.run_steps(2);
    p.get_by_label("All searches are paused.");
}

/// The archive has the UID for one patient, and the library for another: nobody may see the
/// images of the other one, and what comes is not joined.
#[test]
fn the_same_uid_of_another_patient_is_not_taken_for_the_study() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", there.port)]);
    // Values of the same length, so that the files stay whole.
    let changed = |bytes: &[u8]| {
        let mut out = bytes.to_vec();
        for (from, to) in [
            (&b"Example^Remote2010"[..], &b"Another^Person20xx"[..]),
            (b"EX-2010", b"QQ-9999"),
        ] {
            let at = out.windows(from.len()).position(|w| w == from).unwrap();
            out[at..at + from.len()].copy_from_slice(to);
        }
        let born = out
            .windows(6)
            .position(|w| w == *b"\x10\0\x30\0DA")
            .unwrap()
            + 8;
        out[born..born + 8].copy_from_slice(b"19010101");
        out
    };
    let has = |b: &[u8], text: &[u8]| b.windows(text.len()).any(|w| w == text);
    let mut files = make_test_data::pacs::archive().into_iter().map(|f| f.1);
    let one = files.find(|f| has(f, b"EX-2010")).unwrap();
    let file = folder.path().join("other.dcm");
    std::fs::write(&file, changed(&one)).unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let job = library.import(vec![file], viewer_library::ImportOptions::default());
    assert_eq!(job.unwrap().wait().unwrap().failed, 0);
    let other = study_of(&mut p, "QQ-9999");

    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    let row = |p: &mut Program| {
        let mut rows = desk(app(p)).query.rows.iter();
        rows.find(|r| r.study.patient_id == "EX-2010")
            .unwrap()
            .clone()
    };
    let before = row(&mut p).study;
    assert!(before.local.is_none() && before.other_patient);
    select(&mut p, "EX-2010");
    p.get_by_label("The library has a study with this UID for another patient");
    p.get_by_label("Retrieve and open").click();
    p.run_steps(2);
    until(&mut p, "study", |a| {
        view(a).is_some_and(StudyView::settled) && desk(a).retrieves.active() == 0
    });
    let own = study_of(&mut p, "EX-2010");
    assert_ne!(own, other);
    assert_eq!(view(app(&mut p)).unwrap().study, own);
    assert_eq!(library.study(own).unwrap().unwrap().image_count, 12);
    assert_eq!(library.study(other).unwrap().unwrap().image_count, 1);

    // The node names somebody else than its files do: nothing is opened by itself.
    let id_of = id(&mut p, "archive");
    let view_id = view(app(&mut p)).unwrap().id;
    app(&mut p).close_view(view_id);
    with_desk(&mut p, |d, _| {
        let what = viewer_pacs::RetrieveRequest {
            study_instance_uid: "2.25.301794261948172.2011".into(),
            series_instance_uid: None,
            expected: Some(5),
            patient: Some(viewer_pacs::PatientKey {
                name: "Somebody^Else".into(),
                id: "ZZ-1".into(),
                birth_date: "19020202".into(),
            }),
        };
        d.retrieves.start(&d.common, id_of, what, true);
    });
    until(&mut p, "told", |a| {
        let last = desk(a).retrieves.list.last().unwrap();
        last.misfiled && !last.is_running()
    });
    let (text, bad) = desk(app(&mut p)).retrieves.list.last().unwrap().text();
    assert!(bad && text.contains("for another patient"), "{text}");
    until(&mut p, "question", |a| desk(a).doubt.is_some());
    p.run_steps(3);
    assert!(view(app(&mut p)).is_none());
    // Both stand side by side, and nothing opens before somebody has decided.
    p.get_by_label("Somebody, Else");
    p.get_by_label("Example, Remote2011");
    p.get_by_label("Cancel").click();
    p.run_steps(3);
    assert!(desk(app(&mut p)).doubt.is_none() && view(app(&mut p)).is_none());
    with_desk(&mut p, |d, _| {
        let last = d.retrieves.list.last().unwrap().what.clone();
        d.common.open_local(last, id_of);
    });
    until(&mut p, "question", |a| desk(a).doubt.is_some());
    p.run_steps(3);
    // The node may have been corrected. This one still says the same.
    let before = desk(app(&mut p)).retrieves.list.len();
    p.get_by_label("Retrieve again").click();
    p.run_steps(2);
    assert_eq!(desk(app(&mut p)).retrieves.list.len(), before + 1);
    until(&mut p, "question", |a| {
        desk(a).doubt.is_some() && desk(a).retrieves.active() == 0
    });
    p.run_steps(3);
    p.get_by_label("Open anyway").click();
    p.run_steps(2);
    until(&mut p, "study", |a| view(a).is_some_and(StudyView::settled));
    let opened = view(app(&mut p)).unwrap().study;
    assert_eq!(opened, study_of(&mut p, "EX-2011"));
}

/// A library can have a study without any name.
#[test]
fn a_study_without_a_patient_is_not_opened_without_a_word() {
    let folder = tempfile::tempdir().unwrap();
    let there = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", there.port)]);
    let mut files = make_test_data::pacs::archive().into_iter().map(|f| f.1);
    let has = |b: &[u8], text: &[u8]| b.windows(text.len()).any(|w| w == text);
    let mut one = files.find(|f| has(f, b"EX-2010")).unwrap();
    // Spaces are no value.
    for text in [&b"Example^Remote2010"[..], b"EX-2010"] {
        let at = one.windows(text.len()).position(|w| w == text).unwrap();
        one[at..at + text.len()].fill(b' ');
    }
    let born = one
        .windows(6)
        .position(|w| w == *b"\x10\0\x30\0DA")
        .unwrap()
        + 8;
    one[born..born + 8].fill(b' ');
    let file = folder.path().join("other.dcm");
    std::fs::write(&file, one).unwrap();
    let library = app(&mut p).library().unwrap().clone();
    let job = library.import(vec![file], viewer_library::ImportOptions::default());
    assert_eq!(job.unwrap().wait().unwrap().failed, 0);
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    select(&mut p, "EX-2010");
    p.get_by_label_contains("Too little is known here");
    let archive = id(&mut p, "archive");
    with_desk(&mut p, |d, _| {
        let study = &d.query.selected_row().unwrap().study;
        let what = viewer_pacs::RetrieveRequest {
            study_instance_uid: study.study_instance_uid.clone(),
            series_instance_uid: None,
            expected: None,
            patient: Some(viewer_pacs::PatientKey::of(study)),
        };
        d.common.open_local(what, archive);
    });
    until(&mut p, "question", |a| desk(a).doubt.is_some());
    p.run_steps(3);
    assert!(view(app(&mut p)).is_none());
    p.get_by_label("Open anyway");
}

/// The answer of a server that was chosen before comes after the user has confirmed another.
#[test]
fn a_late_certificate_changes_nothing() {
    use super::shared::Step;
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[]);
    // Both take connections and say nothing, so only the test answers.
    let silent = || TcpListener::bind("127.0.0.1:0").unwrap();
    let (first, second) = (silent(), silent());
    let at = |l: &TcpListener| l.local_addr().unwrap().to_string();
    with_desk(&mut p, |d, _| {
        let number = |d: &Desk| d.shared.form.as_ref().unwrap().check.number;
        d.shared.choose("Ward 3", &at(&first), &d.common);
        let before = number(d);
        d.shared.choose("Ward 3", &at(&second), &d.common);
        let now = number(d);
        assert_ne!(before, now);
        let answer = |d: &mut Desk, number, print| {
            let step = Step::Certificate(number, Ok([print; 32]));
            d.shared.receive(step, &d.common);
        };
        let agreed = |d: &Desk| d.shared.form.as_ref().unwrap().check.agreed();
        answer(d, now, 7);
        assert_eq!(agreed(d), None);
        let form = d.shared.form.as_mut().unwrap();
        (form.user, form.password) = ("friend".into(), "made up".into());
        form.check.same = true;
        answer(d, before, 8);
        assert_eq!(agreed(d), Some([7; 32]));
        // What is stored is the one that the user has confirmed, with its address.
        let config = d.shared.form.as_ref().unwrap().read().unwrap();
        let web = config.web.unwrap();
        assert_eq!(web.certificate, Some([7; 32]));
        assert!(web.address.contains(&at(&second)));
        // Whatever is shown anew has to be compared anew.
        answer(d, now, 9);
        assert_eq!(agreed(d), None);
    });
}

/// Another viewer whose web server shares its library, with one account.
fn sharing(folder: &Path) -> (viewer_web::WebServer, u16) {
    let data = folder.join("shared-data");
    std::fs::create_dir_all(&data).unwrap();
    for (name, bytes) in make_test_data::pacs::archive() {
        std::fs::write(data.join(name.replace('/', "-")), bytes).unwrap();
    }
    let library = Library::open(folder.join("shared")).unwrap();
    let options = viewer_library::ImportOptions::default();
    library.import(vec![data], options).unwrap().wait();
    let server = viewer_web::WebServer::open(library).unwrap();
    let account = viewer_web::AccountConfig {
        name: "friend".into(),
        albums: None,
        files: true,
        ..Default::default()
    };
    server.add_account(&account, "seven quiet lamps").unwrap();
    let own = folder.join("shared-certificate");
    std::fs::create_dir(&own).unwrap();
    let port = free_port();
    let settings = viewer_web::WebSettings {
        enabled: true,
        port,
        tls: Some(viewer_web::create_certificate(&own, &[]).unwrap()),
        ..Default::default()
    };
    server.set_settings(&settings).unwrap();
    let began = Instant::now();
    while !matches!(server.state(), viewer_web::WebState::Running { .. }) {
        assert!(began.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(10));
    }
    (server, port)
}

#[test]
fn the_library_of_another_viewer() {
    let folder = tempfile::tempdir().unwrap();
    let (server, port) = sharing(folder.path());
    let mut p = program(folder.path(), &[]);
    tab(&mut p, SHARED);
    p.get_by_label("Find on the network");
    let settled = |a: &App| desk(a).shared.settled();
    with_desk(&mut p, |d, _| {
        d.shared.typed = format!("127.0.0.1:{port}");
    });
    p.run_steps(2);
    p.get_by_label("Go on").click();
    p.step();
    until(&mut p, "certificate", settled);
    let shown = match server.state() {
        viewer_web::WebState::Running { fingerprint, .. } => fingerprint.unwrap(),
        state => panic!("{state:?}"),
    };
    p.get_by_label(&shown);
    // No password is asked for before the fingerprint was compared.
    assert!(p.query_by_label("Password").is_none());
    p.get_by_label("It is the same fingerprint").click();
    p.run_steps(2);
    p.get_by_label("Password");
    let fill = |p: &mut Program, password: &str| {
        with_desk(p, |d, _| {
            let form = d.shared.form.as_mut().unwrap();
            (form.name, form.user) = ("Ward 3".into(), "friend".into());
            form.password = password.into();
        });
        p.run_steps(2);
        p.get_by_label("Connect").click();
        p.step();
        until(p, "login", settled);
    };
    fill(&mut p, "not the right one");
    assert!(desk(app(&mut p)).common.nodes.is_empty());
    p.get_by_label_contains("The library did not let us in");
    fill(&mut p, "seven quiet lamps");
    until(&mut p, "node", |a| desk(a).common.nodes.len() == 1);
    assert!(desk(app(&mut p)).shared.form.is_none());

    p.get_by_label("Show its studies").click();
    p.run_steps(3);
    until(&mut p, "studies", |a| desk(a).query.rows.len() == 3);
    searched(&mut p);
    let node = id(&mut p, "Ward 3");
    let ended = desk(app(&mut p)).query.ended(node).unwrap().end;
    assert_eq!(ended, QueryEnd::Complete);
    // It is protected, so nothing warns of it.
    assert!(p.query_by_label("not encrypted").is_none());
    select(&mut p, "EX-2010");
    with_desk(&mut p, |d, cx| {
        d.query.fetch(None, false, &d.common, &mut d.retrieves, cx);
    });
    until(&mut p, "retrieved", |a| desk(a).retrieves.active() == 0);
    let library = app(&mut p).library().unwrap().clone();
    let study = study_of(&mut p, "EX-2010");
    assert_eq!(library.study(study).unwrap().unwrap().image_count, 12);
    drop(server);
}

/// The study in `media::with_rois`, with a key image: its second one, with a report and a mask.
fn with_regions(folder: &Path, p: &mut Program) -> StudyId {
    make_test_data::media::with_rois(folder).unwrap();
    let library = app(p).library().unwrap().clone();
    let job = library.import(vec![folder.to_owned()], Default::default());
    job.unwrap().wait().unwrap();
    app(p).request(Request::LibraryChanged);
    let study = study_of(p, "EX-7003");
    let series = library.series(study).unwrap();
    let images = series.iter().find(|s| s.modality == "CT").unwrap().id;
    let second = library.frame_entries(images).unwrap()[1].image;
    library.set_key_image(second, 0, true).unwrap();
    study
}

fn dialog(p: &mut Program, command: Command) {
    app(p).request(Request::To(Kind::Pacs, command));
    p.run_steps(3);
    until(p, "dialog", |a| {
        let send = desk(a).send.as_ref();
        send.is_some_and(|s| s.found.is_some() && s.contents.is_some())
    });
    // The dialog is centred with the size of the frame before.
    p.run_steps(4);
}

#[test]
fn key_images_are_sent_with_and_without_rois() {
    let (folder, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let other = Other::start(None);
    let mut p = program(folder.path(), &[other.node("Ward")]);
    let study = with_regions(data.path(), &mut p);
    let sent = |a: &App, jobs: usize| {
        let all = &desk(a).transfers.jobs;
        all.len() == jobs && all.iter().all(|j| j.counts.is_complete())
    };
    let command = Command::SendStudies(vec![study]);
    dialog(&mut p, command.clone());
    p.get_by_label("Send 1 study to Ward");
    p.get_by_label("Only key images").click();
    p.run_steps(2);
    p.get_by_label("With the ROIs").click();
    p.run_steps(2);
    p.get_by_label("1 file");
    p.get_by_label("Send key images of 1 study to Ward").click();
    p.run_steps(2);
    until(&mut p, "sent", |a| sent(a, 1));
    assert_eq!(other.images(), 1);

    dialog(&mut p, command);
    p.get_by_label("Only key images").click();
    p.run_steps(2);
    p.get_by_label("3 files");
    p.get_by_label("Send key images of 1 study to Ward").click();
    p.run_steps(2);
    until(&mut p, "sent", |a| sent(a, 2));
    assert_eq!(other.images(), 3);

    // The files with ROIs, of Horos and of this program, are gone: they stay here, and that they are missing is told.
    let library = app(&mut p).library().unwrap().clone();
    let files = library.files_by_study(study).unwrap();
    let report = "1.2.840.10008.5.1.4.1.1.88.";
    let is_report = |f: &&viewer_library::StoredFile| {
        let class = f.sop_class_uid.as_deref();
        class.is_some_and(|c| c.starts_with(report))
    };
    for file in files.iter().flat_map(|f| &f.1).filter(is_report) {
        std::fs::remove_file(&file.path).unwrap();
    }
    dialog(&mut p, Command::SendStudies(vec![study]));
    p.get_by_label("Only key images").click();
    p.run_steps(2);
    p.get_by_label("1 file");
    p.get_by_label_contains("Not readable: 2 files that may have ROIs on the key images.");
    p.get_by_label("With the ROIs").click();
    p.run_steps(2);
    assert!(p.query_by_label_contains("Not readable").is_none());
    p.get_by_label("Cancel").click();
    p.run_steps(2);

    // Without key images nothing can be sent.
    let without = study_of(&mut p, "EX-2000");
    dialog(&mut p, Command::SendStudies(vec![without]));
    p.get_by_label("Only key images").click();
    p.run_steps(2);
    p.get_by_label("These studies have no key images.");
    let send = "Send key images of 1 study to Ward";
    let send = p.get_by_role_and_label(egui::accesskit::Role::Button, send);
    assert!(send.accesskit_node().is_disabled());
}

#[test]
fn a_rule_is_applied_to_the_selection() {
    let folder = tempfile::tempdir().unwrap();
    let other = Other::start(None);
    let mut p = program(folder.path(), &[other.node("Ward")]);
    let studies = vec![study_of(&mut p, "EX-2000"), study_of(&mut p, "EX-2001")];
    dialog(&mut p, Command::ApplyRule(studies.clone()));
    p.get_by_label("There is no routing rule yet.");
    p.get_by_label("Cancel").click();
    p.run_steps(2);

    let node = id(&mut p, "Ward");
    with_desk(&mut p, |d, _| {
        let rule = viewer_pacs::RuleConfig {
            name: "Backup".into(),
            enabled: false,
            node,
            filter: viewer_library::StudyFilter {
                modalities: vec!["CT".into()],
                ..Default::default()
            },
            trigger: viewer_pacs::Trigger::Received,
            images_only: false,
            schedule: viewer_pacs::Schedule::Now,
            earlier: None,
        };
        let store = move |s: &PacsService| s.add_rule(&rule).map(drop);
        d.common.change("not stored", store);
        d.common.read_rules();
    });
    until(&mut p, "rule", |a| desk(a).common.rules.len() == 1);
    dialog(&mut p, Command::ApplyRule(studies.clone()));
    p.get_by_label("Every study with CT is sent to Ward at once.");
    p.get_by_label("Send 2 studies by “Backup”").click();
    p.run_steps(2);
    until(&mut p, "sent", |a| {
        let jobs = &desk(a).transfers.jobs;
        jobs.len() == 1 && jobs[0].counts.is_complete()
    });
    assert_eq!(other.images(), 6);
    // What was left out is told.
    until(&mut p, "note", |a| a.trouble.is_some());
    let told = app(&mut p).trouble.clone().unwrap();
    assert!(
        told.contains("1 study does not match the conditions"),
        "{told}"
    );

    dialog(&mut p, Command::ApplyRule(studies[1..].to_vec()));
    with_desk(&mut p, |d, _| d.send.as_mut().unwrap().send(&d.common));
    until(&mut p, "answer", |a| {
        desk(a).send.as_ref().is_some_and(|s| s.wrong.is_some())
    });
    assert_eq!(other.images(), 6);
}

#[test]
fn a_list_of_nodes_goes_to_another_computer() {
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let path = two.path().join("nodes.json");
    let mut p = program(one.path(), &[node("Ward", 4242), node("Archive", 4243)]);
    tab(&mut p, SETTINGS);
    with_desk(&mut p, |d, _| {
        d.nodes.picked(Purpose::NodeList, &path, &d.common);
    });
    p.run_steps(2);
    until(&mut p, "written", |a| desk(a).nodes.settled());
    p.run_steps(2);
    p.get_by_label("2 nodes are in the file, without passwords and certificates.");

    let mut p = program(two.path(), &[node("Archive", 1)]);
    tab(&mut p, SETTINGS);
    let read = |p: &mut Program, path: &Path| {
        with_desk(p, |d, _| d.nodes.picked(Purpose::NewNodes, path, &d.common));
        p.run_steps(2);
        until(p, "read", |a| desk(a).nodes.settled());
        p.run_steps(2);
    };
    read(&mut p, &path);
    let text = "Add 1 new node? 1 entry has a name that is in the list already";
    p.get_by_label_contains(text);
    assert_eq!(desk(app(&mut p)).common.nodes.len(), 1);
    p.get_by_label("Add them").click();
    p.run_steps(2);
    until(&mut p, "added", |a| desk(a).common.nodes.len() == 2);
    let ward = id(&mut p, "Ward");
    let nodes = &desk(app(&mut p)).common.nodes;
    let of = |n: &NodeId| nodes.iter().find(|x| x.id == *n).unwrap().config.port;
    assert_eq!(of(&ward), 4242);
    assert!(nodes.iter().any(|n| n.config.port == 1));
    read(&mut p, &path);
    p.get_by_label("The file has no node that is new here.");
    std::fs::write(&path, "{").unwrap();
    read(&mut p, &path);
    p.get_by_label_contains("this is not a list of nodes");
}

#[test]
fn nodes_with_similar_names_are_told_apart_by_their_titles() {
    let folder = tempfile::tempdir().unwrap();
    let named = |name: &str, title: &str| {
        let mut node = node(name, 4242);
        node.ae_title = title.into();
        node
    };
    let nodes = [named("Archive", "STORE_A"), named("Archive 2", "STORE_B")];
    let mut p = program(folder.path(), &nodes);
    p.set_size(egui::vec2(1600.0, 960.0));
    tab(&mut p, QUERY);
    p.run_steps(3);
    let name = p.get_by_label("Archive 2").rect();
    let title = p.get_by_label("STORE_B").rect();
    assert!(title.left() >= name.right() && title.left() < name.right() + 20.0);
    assert!((title.center().y - name.center().y).abs() < 3.0);
    p.get_by_label("STORE_A");
    // What can be done with a result is seen before there is one.
    for button in ["Retrieve", "Retrieve and open", "Show series"] {
        let node = p.get_by_label(button);
        assert!(node.accesskit_node().is_disabled(), "{button}");
    }
}

#[test]
fn all_nodes_are_seen_together_and_the_rules_have_a_page() {
    use super::nodes::cells;
    let mut far = node("far", 11112);
    far.retrieve = viewer_pacs::RetrieveMethod::Move;
    assert_eq!(cells(&far), ["far", "127.0.0.1", "11112", "FAR", "C-MOVE"]);
    far.for_query = false;
    assert_eq!(cells(&far)[4], "only sending");
    let folder = tempfile::tempdir().unwrap();
    let mut p = program(folder.path(), &[node("near", 4242), far]);
    tab(&mut p, SETTINGS);
    p.run_steps(3);
    p.get_by_label("far").click();
    p.run_steps(2);
    let form = |p: &mut Program| with_desk(p, |d, _| d.nodes.form.port.clone());
    assert_eq!(form(&mut p), "11112");
    tab(&mut p, RULES);
    p.run_steps(3);
    // At once, without scrolling.
    let rules = p.get_by_label_contains("New rule").rect();
    assert!(rules.top() < 300.0, "{rules:?}");
}

#[test]
fn the_part_below_the_results_shows_all_its_lines() {
    let folder = tempfile::tempdir().unwrap();
    let archive = archive(Manner::Good);
    let mut p = program(folder.path(), &[node("archive", archive.port)]);
    tab(&mut p, QUERY);
    search(&mut p, true);
    searched(&mut p);
    p.run_steps(3);
    let before = p.get_by_label("Retrieve").rect();
    select(&mut p, "EX-2010");
    p.run_steps(3);
    let button = p.get_by_label("Retrieve").rect();
    let last = p.get_by_label("The series are asked for only when you want to see them.");
    let status = p.get_by_label("PACS").rect();
    assert!(last.rect().bottom() + 4.0 < status.top());
    // Its buttons are where they were before a study was chosen.
    assert!(
        (button.top() - before.top()).abs() < 1.5,
        "{before} {button}"
    );
}
