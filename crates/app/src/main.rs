//! The viewer application. See `--help`.

// A console window next to the program would confuse people. Debug builds keep it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapter;
mod app;
mod args;
mod arrange;
mod backup;
mod bench;
mod browser;
mod control;
mod cpr;
mod databases;
mod desktop;
mod documents;
mod feature;
mod films;
mod flow;
mod gpu_info;
mod guide;
mod handout;
mod handover;
mod hero;
mod icon;
mod keys;
mod length;
mod look;
mod lost;
mod made;
mod mail;
mod media;
mod metadata;
mod migrate;
mod movie;
mod mpr;
mod opening;
mod overflow;
mod pacs;
mod place;
mod plugins;
mod preferences;
mod print;
mod prototype;
mod report;
mod restart;
mod roi;
mod session;
mod settings;
mod shell;
mod tasks;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod theme;
mod timing;
mod toolbar;
mod viewer;
mod volume3d;
mod web;

use args::Mode;
use std::process::ExitCode;

fn main() -> ExitCode {
    report::pages::if_child();
    attach_console();
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n\n{}", args::HELP);
            return ExitCode::from(2);
        }
    };
    let done = |result: Result<(), String>| result.map(|()| 0);
    let result = match args.mode {
        Mode::Help => {
            println!("{}", args::HELP);
            Ok(0)
        }
        Mode::GpuInfo => done(gpu_info::report(&args)),
        Mode::GpuThreads { original } => done(gpu_info::threads(&args, original)),
        Mode::Prototype => done(prototype::run(&args)),
        Mode::Viewer => match args.bench {
            Some(frames) => done(bench::run(&args, frames)),
            None => app::run(&args),
        },
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            report_error(&message, args.mode != Mode::Viewer || args.unattended());
            ExitCode::FAILURE
        }
    }
}

pub fn report_error(message: &str, unattended: bool) {
    eprintln!("error: {message}");
    if !unattended {
        show_error(message);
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

/// In a window, as nobody sees the output of a program without a console.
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
