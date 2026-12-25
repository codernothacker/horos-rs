//! Modules that do what they should not. Each of them ends with a sentence, in time, and the
//! program goes on.

mod common;

use common::{IMAGES, IMPORTS, MESSAGE, go, input, manifest, wasm};
use std::sync::Arc;
use std::time::{Duration, Instant};
use viewer_plugin::{Control, Ended, Job, Limits, Manifest, Module, ModuleError, RoiInfo, run};

fn end_of(more: &str, functions: &str) -> String {
    let (out, images, _) = go(more, functions, input(3));
    let _ = images;
    out.expect_err("it ended well").to_string()
}

/// What `run` does, in a plug-in for messages.
fn says(body: &str) -> String {
    end_of(MESSAGE, &format!("(func (export \"run\") {body})"))
}

#[test]
fn endless_loops_are_ended() {
    for body in [
        "(loop $l (br $l))",
        // Hardly any steps of its own.
        "(loop $l (call $progress (f64.const 0.5)) (br $l))",
        "(loop $l (call $frame_read (i32.const 0) (i32.const 0) (i32.const 48)) (br $l))",
        // Much work in a single step.
        "(drop (memory.grow (i32.const 2000)))
         (loop $l (memory.fill (i32.const 0) (i32.const 7) (i32.const 131000000)) (br $l))",
    ] {
        let begun = Instant::now();
        let e = says(body);
        assert!(e.contains("longer than 1 s"), "{body}: {e}");
        let took = begun.elapsed();
        assert!(
            took > Duration::from_millis(900) && took < Duration::from_secs(10),
            "{took:?}"
        );
    }
}

/// Reading does not count, but only once for each image.
#[test]
fn slow_reading_does_not_make_time() {
    struct Slow;
    impl viewer_plugin::Images for Slow {
        fn read(&self, _: usize) -> Result<Arc<[f32]>, String> {
            std::thread::sleep(Duration::from_millis(300));
            Ok(vec![0.0; 48].into())
        }
        fn mask(&self, _: usize) -> Option<Vec<u8>> {
            None
        }
        fn write(&self, _: usize, _: Vec<f32>) -> Result<(), String> {
            Ok(())
        }
    }
    let manifest = Arc::new(Manifest::read(&manifest(IMAGES)).unwrap());
    let go = |images: usize, body: &str| {
        let module = Module::new(&wasm(&format!("(func (export \"run\") {body})")), &manifest);
        let job = Job {
            manifest: Arc::clone(&manifest),
            input: input(images),
            images: Arc::new(Slow),
            limits: Limits {
                seconds: 1,
                threads: 1,
            },
        };
        let begun = Instant::now();
        let end = run(&module.unwrap(), job, &Arc::new(Control::default()));
        (end, begun.elapsed())
    };
    let read =
        |n: usize| format!("(call $frame_read (i32.const {n}) (i32.const 0) (i32.const 48))");
    let write =
        |n: usize| format!("(call $frame_write (i32.const {n}) (i32.const 0) (i32.const 48))");
    // 1.8 s of reading, and hardly any of its own.
    let all: String = (0..6).map(|n| read(n) + &write(n)).collect();
    let (end, took) = go(6, &all);
    assert!(end.is_ok() && took > Duration::from_millis(1700), "{end:?}");
    // Ten images again and again: 3 s for the first time, 1 s of its own, and the last one.
    let again: String = (0..10).map(read).collect();
    let (end, took) = go(10, &format!("(loop $l {again} (br $l))"));
    assert_eq!(end, Err(Ended::TooLong(1)));
    assert!(took < Duration::from_millis(5500), "{took:?}");
}

#[test]
fn the_user_can_stop_it() {
    let manifest = Arc::new(Manifest::read(&manifest(MESSAGE)).unwrap());
    let module = Module::new(
        &wasm("(func (export \"run\") (loop $l (br $l)))"),
        &manifest,
    );
    let control = Arc::new(Control::default());
    let job = Job {
        manifest,
        input: input(1),
        images: Arc::new(common::Made::default()),
        limits: Limits {
            seconds: 60,
            threads: 1,
        },
    };
    let begun = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            control.stop();
        });
        assert_eq!(run(&module.unwrap(), job, &control), Err(Ended::Cancelled));
    });
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn memory_has_a_limit() {
    let more = format!("{MESSAGE},\"memory_mb\":4");
    // Until it gets no more, and then it gives up, as programs do.
    let body = "(loop $l (br_if $l (i32.ne (memory.grow (i32.const 1)) (i32.const -1))))
        unreachable";
    let e = end_of(&more, &format!("(func (export \"run\") {body})"));
    assert!(e.contains("more memory than the 4 MB"), "{e}");
    // One that can live with it goes on.
    let (out, ..) = go(
        &more,
        "(func (export \"run\") (drop (memory.grow (i32.const 60000))))",
        input(1),
    );
    out.unwrap();
    // A table is memory, too.
    let table = "(table 1 funcref) (func (export \"run\")
        (if (i32.ne (table.grow (ref.null func) (i32.const 100000000)) (i32.const -1))
            (then unreachable)))";
    go(MESSAGE, table, input(1)).0.unwrap();
}

#[test]
fn traps_are_told() {
    for (body, why) in [
        ("unreachable", "gave up"),
        ("(drop (i32.load (i32.const -1)))", "left its memory"),
        ("(drop (i32.div_s (i32.const 1) (i32.const 0)))", "divided"),
        ("(drop (i32.trunc_f64_s (f64.const nan)))", "too large"),
    ] {
        let e = says(body);
        assert!(e.contains(why), "{e}");
    }
    let e = end_of(MESSAGE, "(func $f (export \"run\") (call $f))");
    assert!(e.contains("called each other too often"), "{e}");
}

#[test]
fn pointers_and_numbers_are_checked() {
    for (body, why) in [
        (
            "(call $input_read (i32.const 65530))",
            "outside its own memory",
        ),
        (
            "(call $input_read (i32.const -1))",
            "outside its own memory",
        ),
        ("(call $output (i32.const 1) (i32.const -1))", "too long"),
        (
            "(call $output (i32.const 65535) (i32.const 2))",
            "outside its own memory",
        ),
        (
            "(call $frame_read (i32.const 3) (i32.const 0) (i32.const 48))",
            "does not exist",
        ),
        (
            "(call $frame_read (i32.const -1) (i32.const 0) (i32.const 48))",
            "does not exist",
        ),
        (
            "(call $frame_read (i32.const 0) (i32.const 0) (i32.const 47))",
            "wrong size",
        ),
        (
            "(call $frame_read (i32.const 0) (i32.const 0) (i32.const -1))",
            "wrong size",
        ),
        (
            "(call $frame_read (i32.const 0) (i32.const 65400) (i32.const 48))",
            "outside its own",
        ),
        (
            "(call $frame_write (i32.const 0) (i32.const 0) (i32.const 48))",
            "not asked for",
        ),
        (
            "(call $mask_read (i32.const 0) (i32.const 0) (i32.const 48))",
            "does not exist",
        ),
        (
            "(call $fail (i32.const 65530) (i32.const 4000))",
            "outside its own memory",
        ),
    ] {
        let e = says(body);
        assert!(e.contains(why), "{body}: {e}");
    }
    let mut with_rois = input(3);
    let roi = RoiInfo::default();
    with_rois.rois = vec![roi.clone(), roi];
    for (roi, count, why) in [
        (0, 47, "wrong size"),
        (1, 48, "has none"),
        (2, 48, "not exist"),
    ] {
        let call = format!("(call $mask_read (i32.const {roi}) (i32.const 0) (i32.const {count}))");
        let run = format!("(func (export \"run\") {call})");
        let e = go(MESSAGE, &run, with_rois.clone()).0.unwrap_err();
        assert!(e.to_string().contains(why), "{e}");
    }
}

#[test]
fn images_have_to_be_whole_and_finite() {
    let write = |n: i32, count: i32| {
        format!("(call $frame_write (i32.const {n}) (i32.const 0) (i32.const {count}))")
    };
    let fine = write(0, 48) + &write(1, 48);
    let nan = "(f32.store (i32.const 20) (f32.const nan))";
    let infinite = "(f32.store (i32.const 20) (f32.const -inf))";
    for (body, why) in [
        (fine.clone(), "did not write image 3"),
        (fine.clone() + &write(2, 47), "image 3 with a wrong size"),
        (fine.clone() + &write(1, 48), "image 2 twice"),
        (fine.clone() + &write(3, 48), "image 4, which was not asked"),
        (fine.clone() + nan + &write(2, 48), "pixel 5 of its image 3"),
        (
            fine.clone() + infinite + &write(2, 48),
            "pixel 5 of its image 3",
        ),
        (String::new(), "did not write image 1"),
    ] {
        let e = end_of(IMAGES, &format!("(func (export \"run\") {body})"));
        assert!(e.contains(why), "{e}");
    }
    let mut coloured = input(2);
    coloured.images[1].colour = true;
    let e = go(IMAGES, "(func (export \"run\"))", coloured)
        .0
        .unwrap_err();
    assert!(e.to_string().contains("colour"), "{e}");
}

#[test]
fn results_are_checked() {
    let gives = |json: &str| {
        let data = json.replace('"', "\\22");
        let length = json.len();
        let call = format!("(call $output (i32.const 16) (i32.const {length}))");
        let functions = format!("(data (i32.const 16) \"{data}\") (func (export \"run\") {call})");
        go(MESSAGE, &functions, input(3)).0
    };
    assert_eq!(
        gives(r#"{"message":"Hello"}"#).unwrap().message.unwrap(),
        "Hello"
    );
    for (json, why) in [
        ("", "cannot be read"),
        ("{", "cannot be read"),
        ("\u{ff}", "cannot be read"),
        (r#"{"message":7}"#, "cannot be read"),
        (r#"{"message":"a","files":[]}"#, "cannot be read"),
        (
            r#"{"rois":[{"image":0,"shape":{"point":[0,0]}}]}"#,
            "manifest does not say",
        ),
    ] {
        let e = gives(json).unwrap_err().to_string();
        assert!(e.contains(why), "{json}: {e}");
    }
    // The text of a failure is as harmless as any other.
    let e = go(
        MESSAGE,
        "(data (i32.const 0) \"No\\00\\1b[2J volume\\ff\")
         (func (export \"run\") (call $fail (i32.const 0) (i32.const 16)))",
        input(1),
    );
    let e = e.0.unwrap_err().to_string();
    assert_eq!(e, "The plug-in says: No [2J volume");
}

#[test]
fn modules_that_do_not_fit_are_refused() {
    let small = Manifest::read(&manifest(&format!("{MESSAGE},\"memory_mb\":1"))).unwrap();
    let read = |text: &str| {
        Module::new(&wat::parse_str(text).unwrap(), &small)
            .err()
            .unwrap()
    };
    let run = r#"(memory (export "memory") 1) (func (export "run"))"#;
    let of = |import: &str| read(&format!("(module {import} {run})"));
    for name in [
        "fd_write",
        "random_get",
        "clock_time_get",
        "environ_get",
        "proc_exit",
    ] {
        let import = format!("(import \"wasi_snapshot_preview1\" \"{name}\" (func))");
        let e = of(&import).to_string();
        assert!(e.contains(&format!("wasi_snapshot_preview1.{name}")), "{e}");
    }
    let later = of(r#"(import "viewer_v2" "input_length" (func (result i32)))"#);
    assert_eq!(later, ModuleError::Version("2".into()));
    // The right name with other numbers, or something else than a function.
    let other = of(r#"(import "viewer_v1" "input_length" (func (result i64)))"#);
    assert!(matches!(other, ModuleError::Import(_)));
    let other = of(r#"(import "viewer_v1" "input_length" (global i32))"#);
    assert!(matches!(other, ModuleError::Import(_)));
    let other = of(r#"(import "viewer_v1" "memory" (memory 1))"#);
    assert!(matches!(
        other,
        ModuleError::Import(_) | ModuleError::Unusable(_)
    ));

    assert_eq!(read("(module)"), ModuleError::NoRun);
    let takes = r#"(module (memory (export "memory") 1) (func (export "run") (param i32)))"#;
    assert_eq!(read(takes), ModuleError::NoRun);
    assert_eq!(
        read(r#"(module (global (export "run") i32 (i32.const 1)))"#),
        ModuleError::NoRun
    );
    assert_eq!(
        read(r#"(module (func (export "run")))"#),
        ModuleError::NoMemory
    );
    let much = r#"(module (memory (export "memory") 17) (func (export "run")))"#;
    assert_eq!(read(much), ModuleError::Memory);
    let start = format!("(module {run} (func $s) (start $s))");
    assert!(matches!(read(&start), ModuleError::Unusable(_)));
    let simd = "(module (memory (export \"memory\") 1) (func (export \"run\")
        (drop (v128.load (i32.const 0)))))";
    let e = read(simd).to_string();
    assert!(e.contains("SIMD"), "{e}");
    let functions = "(func)".repeat(10_001);
    assert!(matches!(
        read(&format!("(module {run} {functions})")),
        ModuleError::Unusable(_)
    ));
    let long = "x".repeat(1 << 20);
    let e = of(&format!("(import \"{long}\" \"{long}\" (func))")).to_string();
    assert!(e.len() < 300, "{}", e.len());

    for bytes in [
        &b""[..],
        b"\0asm",
        b"MZ",
        b"\0asm\x01\0\0\0\x01\xff\xff\xff\xff\x7f",
    ] {
        let e = Module::new(bytes, &small).err();
        assert!(e.is_some());
    }
    // Each part of a good module cut off.
    let whole = wat::parse_str(format!("(module {IMPORTS} {run})")).unwrap();
    for n in 0..whole.len() {
        // The names of the functions at the end are not needed.
        let names = whole[n] == 0;
        assert!(Module::new(&whole[..n], &small).is_err() || names, "{n}");
    }
}

#[test]
fn the_program_goes_on_after_all_of_that() {
    let _ = says("unreachable");
    let copy = "(func (export \"run\") (local $i i32)
        (call $input_read (i32.const 1024))
        (loop $l
          (call $frame_read (local.get $i) (i32.const 0) (i32.const 48))
          (call $frame_write (local.get $i) (i32.const 0) (i32.const 48))
          (br_if $l (i32.lt_u (local.tee $i (i32.add (local.get $i) (i32.const 1)))
            (i32.const 3)))))";
    let (out, images, control) = go(IMAGES, copy, input(3));
    out.unwrap();
    assert_eq!(control.progress(), 1.0);
    let written = images.written.lock().unwrap();
    assert_eq!(written.len(), 3);
    assert_eq!(written[2].1[8 + 3], common::value(2, 3, 1));
}
