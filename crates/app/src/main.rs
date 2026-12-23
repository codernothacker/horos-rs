//! Prototype viewer on synthetic images. See `--help`.

mod app;
mod args;
mod gpu_info;
mod pane;
mod synthetic;
mod timing;

use args::Mode;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n\n{}", args::HELP);
            return ExitCode::from(2);
        }
    };
    let result = match args.mode {
        Mode::Help => {
            println!("{}", args::HELP);
            Ok(())
        }
        Mode::GpuInfo => gpu_info::report(&args),
        Mode::Window => app::run(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
