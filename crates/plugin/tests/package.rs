//! Packages and manifests, good ones and those that want to harm.

mod common;

use common::{IMAGES, MESSAGE, manifest, wasm};
use std::io::{Cursor, Write};
use viewer_plugin::{Manifest, Package, PackageError, Store, StoreError, Value, Values, pack};
use zip::write::{ExtendedFileOptions, FileOptions, SimpleFileOptions};
use zip::{CompressionMethod, ZipWriter};

const RUN: &str = "(func (export \"run\"))";

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn error(bytes: &[u8]) -> PackageError {
    Package::read(bytes).err().expect("it was accepted")
}

#[test]
fn a_package_comes_back_as_it_was() {
    let bytes = pack(&manifest(MESSAGE), &wasm(RUN), Some(b"MIT"), None).unwrap();
    let package = Package::read(&bytes).unwrap();
    assert_eq!(package.manifest.title(), "Test 1.0");
    assert_eq!(package.licence.as_deref(), Some("MIT"));
    // As `shasum -a 256` says it.
    assert_eq!(package.hash.len(), 64);
    assert_eq!(
        pack(&manifest(MESSAGE), &wasm(RUN), Some(b"MIT"), None).unwrap(),
        bytes
    );
}

#[test]
fn other_contents_and_paths_are_refused() {
    let (m, w) = (manifest(MESSAGE), wasm(RUN));
    let good: [(&str, &[u8]); 2] = [("plugin.json", &m), ("module.wasm", &w)];
    Package::read(&zip(&good)).unwrap();
    for name in [
        "../plugin.json",
        "/module.wasm",
        "a/../module.wasm",
        "..\\..\\evil.dll",
        "C:\\Windows\\evil.dll",
        "module.wasm:stream",
        "MODULE.WASM",
        "module.wasm ",
        "plugin.json/",
        "evil.exe",
        "NUL",
        "",
    ] {
        let bytes = zip(&[good[0], good[1], (name, b"x")]);
        assert_eq!(error(&bytes), PackageError::OtherEntry, "{name}");
    }
    assert_eq!(
        error(&zip(&good[..1])),
        PackageError::Missing("module.wasm")
    );
    assert_eq!(
        error(&zip(&good[1..])),
        PackageError::Missing("plugin.json")
    );
    assert!(matches!(error(&zip(&[])), PackageError::Missing(_)));
    assert!(matches!(error(b""), PackageError::NotAPackage(_)));
    assert!(matches!(error(&w), PackageError::NotAPackage(_)));
    assert!(matches!(error(&[0; 100]), PackageError::NotAPackage(_)));
    let mut link = ZipWriter::new(Cursor::new(Vec::new()));
    link.add_symlink("module.wasm", "/etc/passwd", SimpleFileOptions::default())
        .unwrap();
    let link = link.finish().unwrap().into_inner();
    assert_eq!(error(&link), PackageError::OtherEntry);
}

#[test]
fn two_entries_with_one_name_are_refused() {
    // The names have the same length, so that one can be written over the other.
    let (m, w) = (manifest(MESSAGE), wasm(RUN));
    let mut bytes = zip(&[
        ("plugin.json", &m),
        ("module.wasm", &w),
        ("LICENSE.txt", b"x"),
    ]);
    while let Some(at) = bytes.windows(11).position(|b| b == b"LICENSE.txt") {
        bytes[at..at + 11].copy_from_slice(b"module.wasm");
    }
    assert!(
        matches!(error(&bytes), PackageError::NotAPackage(_)),
        "{}",
        error(&bytes)
    );
}

#[test]
fn bombs_do_not_go_off() {
    let m = manifest(MESSAGE);
    let zeros = vec![0u8; 17 << 20];
    let bytes = zip(&[("plugin.json", &m), ("module.wasm", &zeros)]);
    assert!(bytes.len() < 1 << 20);
    assert_eq!(error(&bytes), PackageError::Bomb("module.wasm"));
    let zeros = vec![0u8; 300 << 10];
    let bytes = zip(&[("plugin.json", &zeros), ("module.wasm", b"")]);
    assert_eq!(error(&bytes), PackageError::Bomb("plugin.json"));
    // The header says that it is small. It is not read for longer, and not believed.
    let mut bytes = zip(&[("plugin.json", &zeros), ("module.wasm", b"")]);
    let size = (zeros.len() as u32).to_le_bytes();
    while let Some(at) = bytes.windows(4).position(|b| b == size) {
        bytes[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
    }
    let e = error(&bytes);
    let refused = matches!(
        e,
        PackageError::Bomb(_) | PackageError::Damaged(_) | PackageError::NotAPackage(_)
    );
    assert!(refused || matches!(e, PackageError::Manifest(_)), "{e}");
    let mut large = zip(&[("plugin.json", &m)]);
    large.resize((16 << 20) + 1, 0);
    assert_eq!(error(&large), PackageError::TooLarge);
    // Far more entries than the four that may be there.
    let names: Vec<String> = (0..2000).map(|n| n.to_string()).collect();
    let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    assert_eq!(error(&zip(&many)), PackageError::OtherEntry);
}

#[test]
fn damaged_files_end_with_an_error() {
    let bytes = pack(
        &manifest(IMAGES),
        &wasm(RUN),
        Some(b"MIT"),
        Some(b"Read me"),
    )
    .unwrap();
    for n in 0..bytes.len() {
        assert!(Package::read(&bytes[..n]).is_err(), "{n}");
        let mut other = bytes.clone();
        other[n] ^= 0x55;
        // Some bytes, such as the time of a file, mean nothing.
        let _ = Package::read(&other);
    }
    // Of a file with a password, which nobody can read.
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options: FileOptions<ExtendedFileOptions> =
        FileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("plugin.json", options).unwrap();
    zip.write_all(&manifest(MESSAGE)).unwrap();
    let mut bytes = zip.finish().unwrap().into_inner();
    bytes[6] |= 1;
    let at = bytes.windows(4).position(|b| b == b"PK\x01\x02").unwrap();
    bytes[at + 8] |= 1;
    assert!(Package::read(&bytes).is_err());
}

#[test]
fn manifests_are_checked() {
    let read = |json: &str| Manifest::read(json.as_bytes()).map_err(|e| e.to_string());
    let base = String::from_utf8(manifest(&format!("{MESSAGE},\"parameters\":[]"))).unwrap();
    read(&base).unwrap();
    for (from, to, why) in [
        ("\"interface\":1", "\"interface\":2", "needs version 2"),
        (
            "\"interface\":1",
            "\"interface\":18446744073709551615",
            "needs version",
        ),
        ("\"interface\":1,", "", "interface"),
        ("\"id\":\"test\"", "\"id\":\"../x\"", "id may have"),
        ("\"name\":\"Test\"", "\"name\":\"\"", "name is empty"),
        ("\"name\":\"Test\"", "\"name\":\"T\\u202eest\"", "not shown"),
        ("\"name\":\"Test\"", "\"name\":\" Test\"", "not shown"),
        (
            "\"kind\":\"other\"",
            "\"kind\":\"report\"",
            "unknown variant",
        ),
        ("[\"message\"]", "[]", "gives is empty"),
        (
            "\"parameters\":[]",
            "\"parameters\":[],\"network\":true",
            "unknown field",
        ),
        ("\"parameters\":[]", "\"parallel\":true", "parallel"),
        ("\"parameters\":[]", "\"memory_mb\":4096", "memory_mb"),
        ("\"parameters\":[]", "\"seconds\":0", "seconds"),
        ("[\"message\"]", "[\"images\"]", ""),
    ] {
        let json = base.replacen(from, to, 1);
        assert_ne!(json, base);
        match read(&json) {
            Err(e) => assert!(!why.is_empty() && e.contains(why), "{to}: {e}"),
            Ok(_) => assert_eq!(why, "", "{to}"),
        }
    }
    let giant = base.replace("Nobody", &"x".repeat(1 << 20));
    assert!(read(&giant).unwrap_err().len() < 300);
    assert!(read(&"[".repeat(1 << 20)).is_err());

    let parameter = |kind: &str| {
        let p = format!("[{{\"id\":\"p\",\"name\":\"P\",\"kind\":{kind}}}]");
        read(&base.replace("\"parameters\":[]", &format!("\"parameters\":{p}")))
    };
    parameter(r#"{"number":{"default":1,"min":0,"max":3}}"#).unwrap();
    for kind in [
        r#"{"number":{"default":4,"min":0,"max":3}}"#,
        r#"{"number":{"default":1,"min":3,"max":0}}"#,
        r#"{"number":{"default":1,"min":-1e300,"max":3}}"#,
        r#"{"number":{"default":1,"min":1e999,"max":3}}"#,
        r#"{"choice":{"default":"a","options":[]}}"#,
        r#"{"choice":{"default":"b","options":[{"id":"a","name":"A"}]}}"#,
        r#"{"choice":{"default":"a","options":[{"id":"a","name":"A"},{"id":"a","name":"B"}]}}"#,
        r#"{"text":{"longest":0}}"#,
        r#"{"text":{"default":"abc","longest":2}}"#,
        r#"{"file":{}}"#,
    ] {
        assert!(parameter(kind).is_err(), "{kind}");
    }
}

#[test]
fn values_stay_within_their_limits() {
    let json = manifest(&format!(
        r#"{MESSAGE},"parameters":[
        {{"id":"n","name":"N","kind":{{"number":{{"default":1,"min":0.5,"max":3,"decimals":1}}}}}},
        {{"id":"s","name":"S","kind":{{"switch":{{"default":true}}}}}},
        {{"id":"t","name":"T","kind":{{"text":{{"longest":3}}}}}},
        {{"id":"c","name":"C","kind":{{"choice":{{"default":"a",
          "options":[{{"id":"a","name":"A"}},{{"id":"b","name":"B"}}]}}}}}}]"#
    ));
    let manifest = Manifest::read(&json).unwrap();
    let defaults = manifest.defaults();
    assert_eq!(manifest.settle(&Values::new()), defaults);
    let number = |v: f64| {
        let values = Values::from([("n".into(), Value::Number(v))]);
        manifest.settle(&values)["n"].clone()
    };
    assert_eq!(number(1.26), Value::Number(1.3));
    assert_eq!(number(9.0), Value::Number(3.0));
    assert_eq!(number(f64::NAN), Value::Number(1.0));
    let wrong = Values::from([
        ("n".into(), Value::Text("1".into())),
        ("s".into(), Value::Switch(false)),
        ("t".into(), Value::Text("a\0bcdef".into())),
        ("c".into(), Value::Text("z".into())),
        ("other".into(), Value::Number(1.0)),
    ]);
    let settled = manifest.settle(&wrong);
    assert_eq!(settled.len(), 4);
    assert_eq!(settled["n"], Value::Number(1.0));
    assert_eq!(settled["s"], Value::Switch(false));
    assert_eq!(settled["t"], Value::Text("a b".into()));
    assert_eq!(settled["c"], Value::Text("a".into()));
}

#[test]
fn the_store_keeps_what_the_user_decided() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("plugins");
    let mine = dir.path().join("computer/plugins.json");
    let open = || Store::open(&at, &mine).unwrap();
    let mut store = open();
    assert!(store.plugins.is_empty());
    let first = pack(
        &manifest(&format!("{MESSAGE},\"patient\":true")),
        &wasm(RUN),
        None,
        None,
    );
    let first = first.unwrap();
    store.install(&first, true, 7).unwrap();
    // The same id again: a new version, without the old permission.
    let second = manifest(MESSAGE);
    let second = String::from_utf8(second).unwrap().replace("1.0", "2.0");
    let second = pack(second.as_bytes(), &wasm(RUN), None, None).unwrap();
    assert!(store.plugins[0].entry.patient);
    store.install(&second, true, 8).unwrap();
    assert_eq!(store.plugins.len(), 1);
    assert!(!store.plugins[0].entry.patient);
    assert_eq!(std::fs::read_dir(&at).unwrap().count(), 1);
    let hash = store.plugins[0].entry.hash.clone();
    store.change(&hash, |e| e.on = false).unwrap();
    store
        .change(&hash, |e| e.error = Some("It gave up.".into()))
        .unwrap();

    let store = open();
    let entry = &store.plugins[0].entry;
    assert_eq!((entry.on, entry.title.as_str()), (false, "Test 2.0"));
    assert_eq!(entry.error.as_deref(), Some("It gave up."));

    // Somebody has put another file in its place.
    std::fs::write(at.join(format!("{hash}.vplug")), &first).unwrap();
    let mut store = open();
    let e = store.plugins[0].package.as_ref().err().unwrap();
    assert!(e.contains("has changed"), "{e}");
    store.remove(&hash).unwrap();
    assert!(open().plugins.is_empty());

    assert!(matches!(
        store.install(b"PK", false, 0),
        Err(StoreError::Package(_))
    ));
}

/// Whoever can write into a library cannot decide for this computer.
#[test]
fn a_library_brings_no_decisions_along() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("library/plugins");
    let [mine, other] = ["mine", "other"].map(|c| dir.path().join(c).join("plugins.json"));
    let asks = manifest(&format!("{MESSAGE},\"patient\":true"));
    let package = pack(&asks, &wasm(RUN), None, None).unwrap();
    let mut store = Store::open(&at, &mine).unwrap();
    store.install(&package, false, 7).unwrap();
    let hash = store.plugins[0].entry.hash.clone();

    // On another computer it is not even read, whatever is in the library beside it.
    let list =
        format!(r#"[{{"hash":"{hash}","title":"T","on":true,"patient":true,"installed":1}}]"#);
    std::fs::write(at.join("installed.json"), &list).unwrap();
    std::fs::write(at.join("plugins.json"), &list).unwrap();
    std::fs::write(at.join("..vplug"), b"x").unwrap();
    std::fs::write(at.join(format!("{}.vplug", "A".repeat(64))), b"x").unwrap();
    let mut store = Store::open(&at, &other).unwrap();
    assert_eq!(store.plugins.len(), 1);
    let one = &store.plugins[0];
    assert!(!one.agreed && !one.entry.on && !one.entry.patient && one.package.is_err());
    store.change(&hash, |e| e.on = true).unwrap();
    assert!(!store.plugins[0].entry.on && !other.exists());
    // Until somebody agrees there.
    let bytes = viewer_plugin::read_file(&store.file(&hash)).unwrap();
    store.install(&bytes, true, 9).unwrap();
    let is = |file| {
        let store = Store::open(&at, file).unwrap();
        let one = &store.plugins[0];
        (
            store.plugins.len(),
            one.agreed,
            one.entry.on,
            one.entry.patient,
        )
    };
    assert_eq!(is(&other), (1, true, true, true));
    assert_eq!(is(&mine), (1, true, true, false), "as it was decided there");

    // A module under the hash of another one is not used.
    let evil = pack(
        &asks,
        &wasm("(func (export \"run\") unreachable)"),
        None,
        None,
    )
    .unwrap();
    std::fs::write(store.file(&hash), evil).unwrap();
    let store = Store::open(&at, &mine).unwrap();
    assert!(store.plugins[0].agreed && store.plugins[0].package.is_err());

    // A damaged file of decisions allows nothing.
    std::fs::write(&mine, "[{").unwrap();
    assert!(!Store::open(&at, &mine).unwrap().plugins[0].agreed);
}

/// It is translated before the user has agreed, and at each start.
#[test]
fn a_module_that_is_slow_to_translate_is_small() {
    let function = format!(
        "(func (block (br_table {} (i32.const 0))))",
        "0 ".repeat(60_000)
    );
    let of = |functions: usize| wasm(&(RUN.to_owned() + &function.repeat(functions)));
    let zip = |module: &[u8]| zip(&[("plugin.json", &manifest(MESSAGE)), ("module.wasm", module)]);
    assert_eq!(error(&zip(&of(72))), PackageError::Bomb("module.wasm"));
    let largest = of(65);
    assert!(largest.len() > 3 << 20);
    let begun = std::time::Instant::now();
    Package::read(&zip(&largest)).unwrap();
    let took = begun.elapsed();
    println!("{} bytes in {took:?}", largest.len());
    assert!(took.as_secs() < 5, "{took:?}");
}
