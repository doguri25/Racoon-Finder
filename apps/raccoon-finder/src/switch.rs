//! What `--winx on|off` ([`crate::winx`]) and `--resident-setting on|off` ([`crate::resident`])
//! have in common: a setting that the system holds too is turned on or off, with no window. The
//! installer runs them for its tasks, hidden, and reads the exit code ([`Exit`]).
//!
//! [`change`] takes the app's instance lock first and keeps it to the end: while the app runs,
//! which owns the settings, nothing is changed. The change goes through the ledger, and the
//! setting is saved once the ledger has it. Nothing is said when it is done; a failure is said in
//! a line, in the language of the app.

use std::ffi::OsString;
use std::io::Write;

use rf_core::{AppPaths, InstallMode};
use rf_ledger::{Ledger, SystemBackend};
use rf_ui::instance::{InstanceError, InstanceLock};
use rf_ui::settings::{self, Settings};
use rf_ui::words;

/// How such a run ended, as the process's exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// The system and the setting are as asked.
    Done = 0,
    /// Something failed: the line said what. The system and the setting are as they were, but
    /// for a disk that fails at the very end: then the app's next start puts right what the
    /// setting does not ask for.
    Failed = 1,
    /// Not here: a portable copy, a system other than Windows, or arguments not understood.
    /// Nothing was changed.
    NotHere = 2,
    /// The app runs (it holds the instance lock): nothing was changed.
    Running = 3,
}

impl Exit {
    /// The process's exit code.
    pub fn code(self) -> u8 {
        self as u8
    }
}

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

/// The arguments are the option followed by something other than exactly `on` or `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage;

/// Reads the arguments after the program's name. `Ok(None)` when the first one is not `option`.
pub fn parse(option: &str, args: &[OsString]) -> Result<Option<Switch>, Usage> {
    let Some((first, rest)) = args.split_first() else {
        return Ok(None);
    };
    if first != option {
        return Ok(None);
    }
    match rest {
        [on] if on == "on" => Ok(Some(Switch::On)),
        [off] if off == "off" => Ok(Some(Switch::Off)),
        _ => Err(Usage),
    }
}

/// What a switch says of itself.
#[derive(Clone, Copy, Debug)]
pub struct Words {
    /// It is not for a portable copy.
    pub portable: fn() -> &'static str,
    /// It failed, for a reason.
    pub failed: fn(&str) -> String,
}

/// Runs `work` on the settings and the ledger of the app with the folders `paths`, on the system
/// `backend`, and saves the settings as it left them; it says why it failed in a line. A portable
/// copy, an app that runs, or settings that cannot be read change nothing.
pub fn change(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    said: Words,
    out: &mut dyn Write,
    work: impl FnOnce(&mut Settings, &mut Ledger) -> Result<(), String>,
) -> Exit {
    if paths.mode() == InstallMode::Portable {
        say(out, (said.portable)());
        return Exit::NotHere;
    }
    let failed = |out: &mut dyn Write, line: &str| {
        say(out, line);
        Exit::Failed
    };
    // Held to the end: the app does not start, and save its settings over these, meanwhile.
    let _lock = match InstanceLock::acquire(paths.data_dir()) {
        Ok(lock) => lock,
        Err(InstanceError::AlreadyRunning(_)) => {
            say(out, words::winx_app_running());
            return Exit::Running;
        }
        Err(error) => return failed(out, &(said.failed)(&error.to_string())),
    };
    let loaded = settings::load(paths.config_dir());
    if !loaded.writable {
        return failed(out, words::winx_settings_unreadable());
    }
    let mut settings = loaded.settings;
    // Before anything changes: settings that cannot be saved would not tell of the change.
    if let Err(error) = settings.try_save(paths.config_dir()) {
        return failed(out, &(said.failed)(&error.to_string()));
    }
    let mut ledger = match Ledger::open(paths, backend) {
        Ok((ledger, _)) => ledger,
        Err(error) => return failed(out, &(said.failed)(&error.to_string())),
    };
    if let Err(line) = work(&mut settings, &mut ledger) {
        return failed(out, &line);
    }
    match settings.save(paths.config_dir()) {
        Ok(()) => Exit::Done,
        Err(error) => failed(out, &(said.failed)(&error.to_string())),
    }
}

/// Writes a line. A closed output (no console, as in a Windows release build) is no failure.
pub fn say(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

/// What the tests of the switches share.
#[cfg(test)]
pub mod tests {
    use std::path::Path;

    use rf_core::{BaseDirs, Os};

    use super::*;

    pub fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// The Windows layout of an app under `root`, installed or portable: pure path logic on
    /// every host. Nothing is read from or written to the real home.
    pub fn layout(root: &Path, portable: bool) -> AppPaths {
        let exe = root.join("bin").join("app.exe");
        std::fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        if portable {
            std::fs::write(exe.with_file_name(rf_core::identity::PORTABLE_MARKER), b"")
                .expect("marker");
        }
        let home = root.join("home");
        let base = BaseDirs {
            app_data: Some(home.join("AppData").join("Roaming")),
            local_app_data: Some(home.join("AppData").join("Local")),
            home: Some(home),
            temp: root.join("tmp"),
        };
        AppPaths::resolve(Os::Windows, &exe, &base).expect("the layout")
    }

    #[test]
    fn a_switch_is_its_option_with_on_or_off() {
        for option in [crate::winx::OPTION, crate::resident::OPTION] {
            let read = |list: &[&str]| parse(option, &args(list));
            assert_eq!(read(&[]), Ok(None));
            assert_eq!(read(&["--cleanup"]), Ok(None));
            assert_eq!(read(&["/tmp"]), Ok(None));
            assert_eq!(read(&[option, "on"]), Ok(Some(Switch::On)));
            assert_eq!(read(&[option, "off"]), Ok(Some(Switch::Off)));
            for odd in [
                &[option][..],
                &[option, "ON"],
                &[option, "yes"],
                &[option, "on", "off"],
                &[option, "off", "--cleanup"],
                &[option, ""],
            ] {
                assert_eq!(read(odd), Err(Usage), "{odd:?}");
            }
        }
        assert_eq!(
            [Exit::Done, Exit::Failed, Exit::NotHere, Exit::Running].map(Exit::code),
            [0, 1, 2, 3]
        );
    }
}
