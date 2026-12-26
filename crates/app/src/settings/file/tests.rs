use super::*;
use std::collections::BTreeSet;
use viewer_pacs::Secret;

/// Each single value of the settings by its path, where lists are one value.
fn leaves(value: &Value, path: &str, found: &mut BTreeSet<String>) {
    if FIELDS.iter().any(|f| f.0 == path) || LOCAL.contains(&path) {
        found.insert(path.into());
        return;
    }
    match value.as_object() {
        Some(all) => {
            for (name, value) in all {
                let dot = if path.is_empty() { "" } else { "." };
                leaves(value, &format!("{path}{dot}{name}"), found);
            }
        }
        None => drop(found.insert(path.into())),
    }
}

/// Never in a file, and not reset either.
const LOCAL: [&str; 9] = [
    // The nodes that are asked, by their numbers in this database.
    "pacs",
    // Links and calls of other programs, with the token.
    "control",
    // Their host names and certificates.
    "print.dicom_printers",
    "print.dicom",
    // How large the monitors of this computer are, measured by the user.
    "viewer.monitors",
    // Numbers of the albums of this database.
    "browser.album_orders",
    // A folder.
    "report.template",
    "report.templates",
    // Always the same as that of the viewer.
    "mpr.text",
];

/// Whoever adds a setting has to decide where it belongs. Empty parts have none.
#[test]
fn every_setting_was_decided_about() {
    let mut found = BTreeSet::new();
    let all = serde_json::to_value(Settings::default()).unwrap();
    leaves(&all, "", &mut found);
    let known = FIELDS.iter().map(|f| f.0.to_owned());
    let known: BTreeSet<String> = known.chain(LOCAL.map(str::to_owned)).collect();
    assert_eq!(found, known);
    for path in &known {
        let part = path.split('.').next().unwrap();
        let named = PARTS.iter().any(|p| p.0 == part);
        assert!(named || LOCAL.contains(&path.as_str()), "{path}");
    }
}

/// Puts a marked value into every setting that can hold one: each text, each list and each
/// place that is empty now, in every part. Returns how many.
fn mark(value: &mut Value, count: &mut usize) {
    let marked = |n: &mut usize| {
        *n += 1;
        Value::String(format!("sentinel-{n}"))
    };
    match value {
        Value::Object(all) if !all.is_empty() => {
            all.values_mut().for_each(|v| mark(v, count));
        }
        Value::Array(all) if !all.is_empty() => all.iter_mut().for_each(|v| mark(v, count)),
        Value::Bool(_) | Value::Number(_) => {}
        other => *other = marked(count),
    }
}

#[test]
fn marked_values_of_secrets_and_places_are_not_in_the_file() {
    let mut s = Settings::default();
    let printer = json!({
        "name": "sentinel printer", "host": "sentinel.host", "ae_title": "SENTINEL",
        "tls": null, "configuration": "sentinel",
    });
    let mut all = serde_json::to_value(&s).unwrap();
    all["print"]["dicom_printers"] = json!([printer]);
    s = strict(&all).unwrap();
    s.print.dicom_printers[0].tls = Some(viewer_dicom_print::Tls {
        roots: Some("/sentinel/authority.pem".into()),
        identity: Some(viewer_dicom_print::Identity {
            certificate: "/sentinel/certificate.pem".into(),
            key: "/sentinel/key.pem".into(),
        }),
        server_name: Some("sentinel".into()),
    });
    s.print.dicom = Some("sentinel printer".into());
    s.control.token = Secret::new("sentinel-token-0123456789-0123456789-0123456789").unwrap();
    (s.control.calls, s.control.port) = (true, 47_110);
    s.pacs.nodes_left_out = vec![471_108];
    s.pacs.on_demand = vec![471_109];
    s.report.template = Some("/sentinel/folder/a.docx".into());
    s.report.templates = vec!["/sentinel/folder/b.docx".into()];
    // All that the program itself would write into the library.
    let own = serde_json::to_string(&s).unwrap();
    let text = String::from_utf8(write(&s).unwrap()).unwrap();
    for word in [
        "sentinel printer",
        "sentinel.host",
        "authority.pem",
        "certificate.pem",
        "key.pem",
        "47110",
        "471108",
        "471109",
        "a.docx",
    ] {
        assert!(own.contains(word) && !text.contains(word), "{word}");
    }
    for word in [
        "sentinel",
        "SENTINEL",
        "token",
        "\"port\"",
        "host",
        "certificate",
        "template",
    ] {
        assert!(!text.contains(word), "{word}");
    }
}

/// Also settings that are added later: whatever they hold, only what is named here goes out.
#[test]
fn only_named_settings_are_written() {
    let mut all = serde_json::to_value(Settings::default()).unwrap();
    for name in ["pacs", "control", "migrate", "media", "cpr", "later"] {
        all[name]["later_secret"] = Value::Null;
    }
    for name in ["program", "viewer", "browser", "mpr", "print", "report"] {
        all[name]["later_secret"] = Value::Null;
    }
    let mut count = 0;
    mark(&mut all, &mut count);
    assert!(count > 20, "{count}");
    let some = for_others(&all);
    let mut texts = BTreeSet::new();
    fn walk(value: &Value, path: &str, texts: &mut BTreeSet<String>) {
        match value {
            Value::Object(all) => {
                for (name, value) in all {
                    walk(value, &format!("{path}.{name}"), texts);
                }
            }
            Value::Array(all) => all.iter().for_each(|v| walk(v, path, texts)),
            Value::String(s) if s.starts_with("sentinel") => drop(texts.insert(path.into())),
            _ => {}
        }
    }
    walk(&some, "", &mut texts);
    // The only settings with a text that is free or not there yet. None of them can hold a
    // password, a key, or a place of this computer.
    let mut known: Vec<&str> = vec![
        ".browser.comments.fields",
        ".browser.list_columns",
        ".browser.rows",
        ".browser.sort",
        ".browser.toolbar.items",
        ".browser.view",
        ".browser.clean.free_gigabytes",
        ".browser.clean.older_than_days",
        ".browser.clean.unopened_for_days",
        ".captures.height",
        ".images.format",
        ".images.height",
        ".keys",
        ".meta_data.toolbar.items",
        ".movie.format",
        ".movie.height",
        ".program.length",
        ".mpr.arrangement",
        ".mpr.curved_toolbar.items",
        ".mpr.toolbar.items",
        ".mpr.volume_toolbar.items",
        ".print.paper",
        ".viewer.dock.items",
        ".viewer.filters",
        ".viewer.mouse.left",
        ".viewer.mouse.right",
        ".viewer.pet.alone",
        ".viewer.pet.on_top",
        ".viewer.pet.opacity",
        ".viewer.rois.name",
        ".viewer.rois.names",
        ".viewer.sync_by",
        ".volume3d.presets",
        ".volume3d.wheel",
    ];
    known.sort_unstable();
    let texts: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        // Own tables and hanging protocols have many, all given by the user.
        .filter(|t| !t.starts_with(".viewer.own.") && !t.starts_with(".viewer.protocols"))
        .collect();
    assert_eq!(texts, known);
}

fn with_much() -> Settings {
    let mut s = Settings::default();
    (s.program.menu_bar, s.program.graphics_memory_mb) = (true, Some(9000));
    s.viewer.rois.color = [0.25, 0.5, 1.0];
    s.viewer.rois.opacity = 0.3;
    s.viewer.annotations = false;
    s.browser.panes.show_history = false;
    s.browser.panes.lower = 222.5;
    s.browser.clean.older_than_days = Some(700);
    s.print.rows = 3;
    s.viewer.filters = vec![viewer_engine::Kernel::sharpen()];
    let action = keys::action("invert").unwrap();
    s.keys.set(action, &[keys::Chord::parse("X").unwrap()]);
    s
}

#[test]
fn what_was_written_is_read_and_local_things_stay() {
    let from = with_much();
    let mut current = Settings::default();
    current.control.token = Secret::new("another-token-0123456789-0123456789-012345").unwrap();
    current.control.calls = true;
    current.report.template = Some("/own/b.docx".into());
    current.program.graphics_memory_mb = Some(500);
    let read = read(&write(&from).unwrap(), &current).unwrap();
    assert!(read.damaged.is_empty());
    let new = &read.settings;
    assert_eq!(
        (new.viewer.clone(), new.keys.clone()),
        (from.viewer.clone(), from.keys.clone())
    );
    assert_eq!((&new.browser, new.print.rows), (&from.browser, 3));
    assert!(new.program.menu_bar);
    // Of this computer.
    assert_eq!(new.program.graphics_memory_mb, Some(500));
    assert_eq!(new.control, current.control);
    assert_eq!(new.report.template, current.report.template);

    let lines = |group| changes(&current, new, group);
    assert_eq!(
        lines(Listed),
        [
            "Program, Always show the menu bar: on instead of off",
            "List of studies, Other studies of the patient beside the table: off instead of on",
            "List of studies, Propose to delete studies older than: 700 days instead of never",
            "Images, Text on the images: None instead of Simple",
            "ROIs, Colour of new ROIs: #4080FF instead of "
                .to_owned()
                .as_str(),
            "ROIs, Opacity of new ROIs: 30 % instead of 100 %",
            "Printing, Images in a column: 3 instead of 5",
        ]
        .map(|l| match l.starts_with("ROIs, Colour") {
            true => format!("{l}{}", color(&current)),
            false => l.to_owned(),
        })
    );
    assert_eq!(lines(Look), ["Sizes of the parts of the list window"]);
    assert_eq!(lines(Keys), ["Invert: X instead of I"]);
    assert_eq!(lines(Own), ["Own filters: 1 instead of 0"]);

    // The user takes some of it.
    let some = combine(&current, new, &[Keys]);
    assert_eq!(some.keys, from.keys);
    assert_eq!(
        (&some.viewer, &some.control),
        (&current.viewer, &current.control)
    );
    let some = combine(&current, new, &[Listed]);
    assert!(!some.mpr.text && some.viewer.filters.is_empty() && some.keys == current.keys);
}

fn color(s: &Settings) -> String {
    let entry = ENTRIES.iter().find(|e| e.name == "Colour of new ROIs");
    entry.unwrap().value(s)
}

#[test]
fn other_files_change_nothing_and_damage_changes_little() {
    let mut current = with_much();
    current.report.template = Some("/own/b.docx".into());
    let why = |text: &str| read(text.as_bytes(), &current).unwrap_err();
    assert!(why("").contains("not a file with settings"));
    assert!(why("[1]").contains("of this program"));
    // The settings of a library can hold a token, so its file is not one of these.
    assert!(why(r#"{"viewer":{}}"#).contains("of this program"));
    assert!(why(r#"{"viewer_settings":2}"#).contains("newer"));
    assert!(why(r#"{"viewer_settings":1,"settings":7}"#).contains("no settings"));
    assert!(why(&" ".repeat(MOST as usize + 1)).contains("too large"));
    // Nor does it get lost in a deep one.
    let deep = format!(
        r#"{{"viewer_settings":1,"settings":{}"#,
        "[".repeat(100_000)
    );
    assert!(why(&deep).contains("not a file"));

    let text = r#"{"viewer_settings":1,"settings":{
        "program": {"graphics_memory_mb": 64},
        "print": {"rows": "x", "columns": 4000000, "paper": "/sentinel"},
        "movie": [1],
        "mpr": {"sync_zoom": true, "memory_mb": 99999999},
        "viewer": {"cine_rate": 1e300, "magnifier": {"size": 1e39}, "rois": {"brush": -7},
                   "filters": [{"name": "", "size": 3, "normalization": 0, "matrix": [1]}]},
        "browser": {"panes": {"lower": 1e39}},
        "control": {"calls": true, "links": true, "token": "sentinel"},
        "pacs": {"on_demand": [1]},
        "keys": {"unknown": ["A"], "invert": ["Escape"]},
        "report": {"template": "/sentinel/c.docx", "names": true}}}"#;
    let r = read(text.as_bytes(), &current).unwrap();
    assert_eq!(r.damaged, ["Printing"]);
    let new = r.settings;
    assert!(new.mpr.sync_zoom && new.report.names);
    assert_eq!((new.print.rows, new.print.columns), (3, 12));
    assert_eq!(new.print.paper, "A4");
    assert_eq!(new.viewer.cine_rate, 120.0);
    assert_eq!(
        (new.viewer.magnifier.size, new.viewer.rois.brush),
        (600.0, 0.5)
    );
    assert!(new.viewer.filters.is_empty() && new.browser.panes.lower == 10_000.0);
    // Never from a file: the network, other programs, folders, and the memory.
    assert_eq!((&new.control, &new.pacs), (&current.control, &current.pacs));
    assert_eq!(new.report.template, current.report.template);
    assert_eq!(new.mpr.memory_mb, current.mpr.memory_mb);
    assert_eq!(new.program, current.program);
    let invert = keys::action("invert").unwrap();
    assert_eq!(new.keys.keys(invert), invert.usual);
    assert_eq!(serde_json::to_value(&new.keys).unwrap(), json!({}));
}

/// Every listed setting has a line in the window, so what a file changes is always seen.
#[test]
fn listed_settings_have_lines() {
    let usual = Settings::default();
    let mut covered = BTreeSet::new();
    for entry in ENTRIES {
        let Some(group) = entry.group() else {
            continue;
        };
        let before = serde_json::to_value(&usual).unwrap();
        for other in entry.others(&usual) {
            assert_ne!(entry.value(&other), entry.value(&usual), "{}", entry.name);
            let after = serde_json::to_value(&other).unwrap();
            for (path, of, _) in FIELDS {
                if get(&before, path) != get(&after, path) {
                    assert_eq!(*of, group, "{path}");
                    covered.insert(*path);
                }
            }
            // The name is left out in two ways, so that can be two lines.
            assert!(!changes(&usual, &other, group).is_empty(), "{}", entry.name);
            let mut back = other;
            entry.reset(&mut back, &usual);
            assert!(entry.is_usual(&back, &usual));
        }
    }
    let listed = FIELDS.iter().filter(|f| matches!(f.1, Listed | Computer));
    let listed: BTreeSet<&str> = listed.map(|f| f.0).collect();
    assert_eq!(covered, listed);
}

/// Each single value of the file as something odd: reading never fails, and what was taken can
/// be written and read again without a change.
#[test]
fn odd_values_are_taken_once_and_for_all() {
    fn places(value: &Value, path: &str, found: &mut Vec<String>) {
        let inside: Vec<(String, &Value)> = match value {
            Value::Object(all) => all.iter().map(|(k, v)| (k.clone(), v)).collect(),
            Value::Array(all) => {
                let numbered = all.iter().enumerate();
                numbered.map(|(n, v)| (n.to_string(), v)).collect()
            }
            _ => Vec::new(),
        };
        found.push(path.to_owned());
        for (name, value) in inside {
            places(value, &format!("{path}/{name}"), found);
        }
    }
    let current = Settings::default();
    let file: Value = serde_json::from_slice(&write(&with_much()).unwrap()).unwrap();
    let mut all = Vec::new();
    places(&file, "", &mut all);
    let long = "x".repeat(5000);
    let mut taken = 0;
    for path in all.iter().filter(|p| !p.is_empty()) {
        for odd in [
            json!(0),
            json!(-1),
            json!(1e300),
            json!(0.3),
            json!(""),
            json!(long),
            json!(null),
            json!(true),
            json!([]),
            json!([0, 0]),
            json!({}),
        ] {
            let mut other = file.clone();
            *other.pointer_mut(path).unwrap() = odd;
            let Ok(first) = read(&serde_json::to_vec(&other).unwrap(), &current) else {
                continue;
            };
            let again = read(&write(&first.settings).unwrap(), &current).unwrap();
            assert!(again.settings == first.settings, "{path}");
            assert!(again.damaged.is_empty(), "{path}");
            taken += 1;
        }
    }
    assert!(taken > 500, "{taken}");
}
