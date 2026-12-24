//! The viewer application. See `--help`.

// A console window next to the program would confuse people. Debug builds keep it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapter;
mod app;
mod args;
mod bench;
mod browser;
mod feature;
mod flow;
mod gpu_info;
mod mpr;
mod pacs;
mod prototype;
mod settings;
mod tasks;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod theme;
mod timing;
mod viewer;

use args::Mode;
use std::process::ExitCode;

fn main() -> ExitCode {
    attach_console();
    let args = match args::parse(std::env::args_os().skip(1)) {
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
        Mode::Prototype => prototype::run(&args),
        Mode::Viewer => match args.bench {
            Some(frames) => bench::run(&args, frames),
            None => app::run(&args),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            if args.mode == Mode::Viewer && !args.unattended() {
                show_error(&message);
            }
            ExitCode::FAILURE
        }
    }
}

/// Output of a program without its own console goes to the one it was started from. Handles
/// that were redirected to a file stay as they are.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY: plain system calls without pointers.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

fn show_error(message: &str) {
    // On macOS dialogs need a running application, and this can come after its end.
    if cfg!(windows) {
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Viewer cannot start")
            .set_description(message)
            .show();
    }
}
