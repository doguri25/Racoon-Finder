#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! The demo app's executable. Its command line names a place to open (WINX-05, [`start`]):
//! `[--select <path>]… [--place home|this-pc|trash|last] [<path>]`, or `--wine`, the request of
//! the Win+E key (WINX-07), which a second start hands to the app that runs. `--cleanup` and
//! `--cleanup-plan` come first: they run the clean removal without a window ([`cleanup`]). So
//! does `--winx on|off`, which puts the app in File Explorer's place for folders or takes it out,
//! and `--resident-setting on|off`, which has it start at sign-in and stay in the tray or no
//! more, for the installer ([`winx`], [`resident`]: exit codes 0 done, 1 failed, 2 not here, 3
//! the app runs), and `--quit`, which ends the app that runs ([`quit`]). Before any of them, the
//! data of an install under the app's earlier names moves to the current ones ([`earlier`]).
//! `--read-file` is for the app alone, which starts itself so for each file it reads apart
//! ([`rf_preview::apart::begin`]), and so are `--show-document`, for each document that a program of
//! the computer shows ([`rf_preview::document::begin`]), and `--convert-files`, for files that are made
//! into others ([`rf_convert::begin`]).

#[cfg(test)]
mod bundle_files;
// Not on Windows, where the places of a Mac are no paths.
#[cfg(all(test, unix))]
mod cask;
mod cleanup;
mod earlier;
#[cfg(test)]
mod install_scripts;
mod quit;
mod resident;
mod start;
mod switch;
#[cfg(test)]
mod windows_installer;
mod winx;

use std::ffi::OsString;
use std::process::ExitCode;

use rf_core::Os;
use rf_platform::bounded::Counted;

/// Counts nothing in the app: only the runs of it that read or convert a file are bounded.
#[global_allocator]
static ALLOCATOR: Counted = Counted;

/// A setting the installer turns on and off ([`switch`]).
struct Setting {
    option: &'static str,
    /// Carries it out, saying a failure to the writer.
    run: fn(switch::Switch, &mut dyn std::io::Write) -> switch::Exit,
    /// What is said of arguments it does not understand.
    usage: fn() -> &'static str,
}

const SETTINGS: [Setting; 2] = [
    Setting {
        option: winx::OPTION,
        run: winx::run,
        usage: rf_ui::words::winx_usage,
    },
    Setting {
        option: resident::OPTION,
        run: resident::run,
        usage: rf_ui::words::resident_usage,
    },
];

#[expect(
    clippy::print_stderr,
    reason = "a startup failure also goes to the terminal it was started from"
)]
fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // The app starts itself to show a document, to read a file or to convert some: that run does
    // nothing else.
    if let Some(exit) = rf_preview::document::begin(&args) {
        return exit;
    }
    if let Some(exit) = rf_preview::apart::begin(&args) {
        return exit;
    }
    // After it: the drawings among the files that are converted are read by yet another run.
    if let Some(exit) = rf_convert::begin(&args) {
        return exit;
    }
    // First of all, on every other path: nothing may read or make the app's folders before an
    // earlier install's data has moved to them.
    earlier::move_data();
    // The language of everything the app says, the clean removal's lines too: chosen once,
    // before any window and before `--cleanup` runs, from the settings (only read here) and the
    // system's language.
    rf_ui::i18n::init(rf_ui::i18n::start_language());
    // Before any window or lock of the app: the clean removal ends a running app itself.
    match cleanup::parse(&args) {
        Ok(Some(command)) => {
            let exit = cleanup::run(command, &mut std::io::stdout().lock());
            return ExitCode::from(exit.code());
        }
        Ok(None) => {}
        Err(cleanup::Usage) => {
            eprintln!("{}", rf_ui::words::cleanup_usage());
            return ExitCode::from(cleanup::Exit::Usage.code());
        }
    }
    // So does this, and nothing more.
    match quit::parse(&args) {
        Ok(true) => {
            let exit = quit::run(&mut std::io::stderr().lock());
            return ExitCode::from(exit.code());
        }
        Ok(false) => {}
        Err(quit::Usage) => {
            eprintln!("{}", rf_ui::words::quit_usage());
            return ExitCode::from(cleanup::Exit::Usage.code());
        }
    }
    // No window either, and before the app's lock: each takes the lock itself, to change nothing
    // while the app runs.
    for Setting { option, run, usage } in SETTINGS {
        match switch::parse(option, &args) {
            Ok(Some(switch)) => {
                let exit = run(switch, &mut std::io::stderr().lock());
                return ExitCode::from(exit.code());
            }
            Ok(None) => {}
            Err(switch::Usage) => {
                eprintln!("{}", usage());
                return ExitCode::from(switch::Exit::NotHere.code());
            }
        }
    }
    // Made whole here: the app that runs, which a second start hands the place to, runs in
    // another folder.
    let current_dir = std::env::current_dir().ok();
    let Ok(start) = start::parse(&args, current_dir.as_deref(), Os::CURRENT) else {
        eprintln!("{}", rf_ui::words::start_usage());
        return ExitCode::from(cleanup::Exit::Usage.code());
    };
    start::leave_the_folder();
    match rf_ui::run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            // A release build on Windows has no console: the user sees why in a window.
            rf_ui::report_startup_failure(&error);
            ExitCode::FAILURE
        }
    }
}
