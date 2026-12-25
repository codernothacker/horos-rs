//! Two made-up printers on this computer, for `--flow-part output` of the app:
//!
//! `cargo run -p viewer-dicom-print --example test_printer -- PORT PORT FOLDER`
//!
//! The first one keeps what it gets as pictures in the folder. The queue of the second one is
//! full after one film. They run until they are stopped.

#[path = "../tests/common/printer.rs"]
mod printer;

use printer::{Film, Manner, TestPrinter};
use std::path::Path;
use std::time::Duration;

fn save(film: &Film, path: &Path) -> std::io::Result<()> {
    let [columns, rows] = film.size();
    let kind = if film.color { "P6" } else { "P5" };
    let mut bytes = format!("{kind}\n{columns} {rows}\n255\n").into_bytes();
    bytes.extend(film.dots());
    std::fs::write(path, bytes)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [good, full, folder] = args.as_slice() else {
        eprintln!("usage: test_printer PORT PORT FOLDER");
        std::process::exit(2);
    };
    let port = |text: &String| text.parse().expect("a port");
    let good = TestPrinter::on(port(good), Manner::default());
    let _full = TestPrinter::on(
        port(full),
        Manner {
            refuses: Some(("print film", 2, 0xC602)),
            ..Manner::default()
        },
    );
    println!("ready");
    let mut saved = 0;
    loop {
        for film in good.films().iter().skip(saved) {
            saved += 1;
            let path = Path::new(folder).join(format!("film-{saved}.pnm"));
            save(film, &path).expect("a place for the films");
            println!("{}", path.display());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
