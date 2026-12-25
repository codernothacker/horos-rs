//! Builds a plug-in, checks it as the program does, and makes the file to install.
//!
//! `cargo run -p viewer-plugin --example pack_plugin -- plugins/median-filter median.vplug`

#[path = "../tests/common/build.rs"]
mod build;

use std::path::Path;
use std::process::ExitCode;

fn pack(args: &[String]) -> Result<(), String> {
    if args.is_empty() || !args.len().is_multiple_of(2) {
        return Err("Needed: the folder of a plug-in and the name of the file to make".into());
    }
    for pair in args.chunks(2) {
        let packed = build::build(Path::new(&pair[0]))?;
        std::fs::write(&pair[1], &packed).map_err(|e| format!("{}: {e}", pair[1]))?;
        let package = viewer_plugin::Package::read(&packed).map_err(|e| e.to_string())?;
        println!("{}: {} bytes", package.manifest.title(), packed.len());
        println!("SHA-256 {}", package.hash);
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match pack(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
