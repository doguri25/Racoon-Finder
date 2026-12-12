//! `--winx on|off` (WINX-01): puts the app in File Explorer's place for folders, or takes it out
//! of it, with no window. The installer runs it for its task `winx` ("탐색기 대체 (실험적)"),
//! hidden, and reads the exit code ([`Exit`]).
//!
//! It reads the settings (Win+E도 and the escape key are theirs), makes or puts back the
//! registration through the ledger ([`rf_ui::winx`]), tells the shell, and saves
//! `replace_explorer` once the ledger has the change. It says nothing when it is done; a failure
//! is said in a line, in the language of the app. It takes the app's instance lock first and
//! keeps it to the end: while the app runs, which owns the settings, nothing is changed.

use std::ffi::OsString;
use std::io::Write;
use std::path::Path;

use rf_core::{AppPaths, InstallMode};
use rf_ledger::{Ledger, SystemBackend};
use rf_ui::instance::{InstanceError, InstanceLock};
use rf_ui::winx::{self, WinxError};
use rf_ui::{settings, words};

/// How a run of `--winx` ended, as the process's exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// The registration and the setting are as asked.
    Done = 0,
    /// Something failed: the line said what. What the run had changed was put back.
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

/// What `--winx` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    On,
    Off,
}

/// The arguments are `--winx` followed by something other than exactly `on` or `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage;

/// Reads the arguments after the program's name. `Ok(None)` when the first one is not `--winx`.
pub fn parse(args: &[OsString]) -> Result<Option<Switch>, Usage> {
    let Some((first, rest)) = args.split_first() else {
        return Ok(None);
    };
    if first != "--winx" {
        return Ok(None);
    }
    match rest {
        [on] if on == "on" => Ok(Some(Switch::On)),
        [off] if off == "off" => Ok(Some(Switch::Off)),
        _ => Err(Usage),
    }
}

/// Runs `switch` for the app on this machine, saying a failure to `out`.
pub fn run(switch: Switch, out: &mut dyn Write) -> Exit {
    if !winx::OFFERED {
        say(out, words::winx_not_here());
        return Exit::NotHere;
    }
    let paths = match AppPaths::detect() {
        Ok(paths) => paths,
        Err(error) => {
            say(out, &words::no_app_folders(error.kind()));
            return Exit::Failed;
        }
    };
    let launcher = std::env::current_exe()
        .ok()
        .map(|exe| winx::launcher_beside(&exe));
    switch_with(
        &paths,
        switch,
        launcher.as_deref(),
        rf_ledger::os_backend(),
        &winx::associations_changed,
        out,
    )
}

/// [`run`] for the folders `paths`, the launcher `launcher` (`None` when the executable's folder
/// is not known), the system `backend` and the shell's `notify`, which the tests make fakes.
pub fn switch_with(
    paths: &AppPaths,
    switch: Switch,
    launcher: Option<&Path>,
    backend: Box<dyn SystemBackend>,
    notify: &dyn Fn(),
    out: &mut dyn Write,
) -> Exit {
    if paths.mode() == InstallMode::Portable {
        say(out, words::winx_portable());
        return Exit::NotHere;
    }
    // Held to the end: the app does not start, and save its settings over these, meanwhile.
    let lock = match InstanceLock::acquire(paths.data_dir()) {
        Ok(lock) => lock,
        Err(InstanceError::AlreadyRunning(_)) => {
            say(out, words::winx_app_running());
            return Exit::Running;
        }
        Err(error) => {
            say(out, &words::winx_failed(&error.to_string()));
            return Exit::Failed;
        }
    };
    let loaded = settings::load(paths.config_dir());
    if !loaded.writable {
        say(out, words::winx_settings_unreadable());
        return Exit::Failed;
    }
    let mut settings = loaded.settings;
    let mut ledger = match Ledger::open(paths, backend) {
        Ok((ledger, _)) => ledger,
        Err(error) => {
            say(out, &words::winx_failed(&error.to_string()));
            return Exit::Failed;
        }
    };
    let options = match switch {
        Switch::Off => None,
        Switch::On => {
            let Some(launcher) = launcher.filter(|launcher| launcher.is_file()) else {
                say(out, words::winx_no_launcher());
                return Exit::Failed;
            };
            Some(winx::Options::new(
                launcher.to_owned(),
                settings.win_e,
                settings.escape_key,
            ))
        }
    };
    let (result, changed) = winx::turn(&mut ledger, options.as_ref());
    if changed {
        notify();
    }
    match result {
        Ok(()) => {}
        Err(WinxError::Portable) => {
            say(out, words::winx_portable());
            return Exit::NotHere;
        }
        Err(error) => {
            say(out, &words::winx_failed(&error.to_string()));
            return Exit::Failed;
        }
    }
    settings.replace_explorer = switch == Switch::On;
    if let Err(error) = settings.save(paths.config_dir()) {
        say(out, &words::winx_failed(&error.to_string()));
        return Exit::Failed;
    }
    drop(lock);
    Exit::Done
}

/// Writes a line. A closed output (no console, as in a Windows release build) is no failure.
fn say(out: &mut dyn Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;

    use rf_core::{BaseDirs, Os};
    use rf_ledger::FakeBackend;
    use rf_ui::settings::{EscapeKey, Settings};

    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_command_line_is_read() {
        assert_eq!(parse(&[]), Ok(None));
        assert_eq!(parse(&args(&["--cleanup"])), Ok(None));
        assert_eq!(parse(&args(&["/tmp"])), Ok(None));
        assert_eq!(parse(&args(&["--winx", "on"])), Ok(Some(Switch::On)));
        assert_eq!(parse(&args(&["--winx", "off"])), Ok(Some(Switch::Off)));
        for odd in [
            &["--winx"][..],
            &["--winx", "ON"],
            &["--winx", "yes"],
            &["--winx", "on", "off"],
            &["--winx", "off", "--cleanup"],
            &["--winx", ""],
        ] {
            assert_eq!(parse(&args(odd)), Err(Usage), "{odd:?}");
        }
        assert_eq!(
            [Exit::Done, Exit::Failed, Exit::NotHere, Exit::Running].map(Exit::code),
            [0, 1, 2, 3]
        );
    }

    /// The Windows layout of an app under `root`, installed or portable: pure path logic on
    /// every host. Nothing is read from or written to the real home.
    fn layout(root: &Path, portable: bool) -> AppPaths {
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

    struct Run {
        exit: Exit,
        said: String,
        notified: usize,
    }

    fn call(paths: &AppPaths, how: Switch, launcher: Option<&Path>, fake: &FakeBackend) -> Run {
        let notified = Cell::new(0);
        let mut out = Vec::new();
        let exit = switch_with(
            paths,
            how,
            launcher,
            Box::new(fake.clone()),
            &|| notified.set(notified.get() + 1),
            &mut out,
        );
        Run {
            exit,
            said: String::from_utf8(out).expect("text"),
            notified: notified.get(),
        }
    }

    fn launcher(root: &Path) -> PathBuf {
        let launcher = winx::launcher_beside(&root.join("bin").join("app.exe"));
        std::fs::write(&launcher, b"").expect("made");
        launcher
    }

    #[test]
    fn on_and_off_change_the_ledger_and_the_setting_and_say_nothing() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let launcher = launcher(root.path());
        let stored = Settings {
            win_e: true,
            escape_key: EscapeKey::Alt,
            ..Settings::default()
        };
        stored.save(paths.config_dir()).expect("saved");
        let fake = FakeBackend::new();

        let on = call(&paths, Switch::On, Some(&launcher), &fake);
        assert_eq!(
            (on.exit, on.said.as_str(), on.notified),
            (Exit::Done, "", 1)
        );
        let settings = settings::load(paths.config_dir()).settings;
        assert!(settings.replace_explorer && settings.win_e);
        let options = winx::Options::new(launcher.clone(), true, EscapeKey::Alt);
        let ledger = Ledger::open(&paths, Box::new(fake.clone()))
            .expect("opened")
            .0;
        assert!(winx::is_current(&ledger, &options));
        drop(ledger);
        // Again: nothing changes, so the shell is not told.
        let again = call(&paths, Switch::On, Some(&launcher), &fake);
        assert_eq!((again.exit, again.notified), (Exit::Done, 0));

        let off = call(&paths, Switch::Off, Some(&launcher), &fake);
        assert_eq!(
            (off.exit, off.said.as_str(), off.notified),
            (Exit::Done, "", 1)
        );
        assert!(!settings::load(paths.config_dir()).settings.replace_explorer);
        let ledger = Ledger::open(&paths, Box::new(fake.clone()))
            .expect("opened")
            .0;
        assert_eq!(ledger.entries(), []);
        for change in winx::changes(&options) {
            assert_eq!(fake.get(&change.target), None, "{change:?}");
        }
    }

    #[test]
    fn a_running_app_a_portable_copy_or_no_launcher_changes_nothing() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();

        // No launcher beside the app: a failure, and the setting stays off.
        let missing = root.path().join("bin").join("missing.exe");
        let run = call(&paths, Switch::On, Some(&missing), &fake);
        assert_eq!(run.exit, Exit::Failed);
        assert!(run.said.contains("rf-open.exe"), "{}", run.said);
        let run = call(&paths, Switch::On, None, &fake);
        assert_eq!(run.exit, Exit::Failed);
        assert!(!settings::load(paths.config_dir()).settings.replace_explorer);

        // The app runs: it holds the lock.
        let launcher = launcher(root.path());
        let held = InstanceLock::acquire(paths.data_dir()).expect("the lock");
        let run = call(&paths, Switch::On, Some(&launcher), &fake);
        assert_eq!((run.exit, run.notified), (Exit::Running, 0));
        assert_ne!(run.said, "");
        drop(held);
        assert_eq!(fake.calls(), []);
        assert!(!paths.config_dir().join(settings::FILE_NAME).exists());

        // A portable copy.
        let portable_root = tempfile::tempdir().expect("a temp dir");
        let portable = layout(portable_root.path(), true);
        for how in [Switch::On, Switch::Off] {
            let run = call(&portable, how, Some(&launcher), &fake);
            assert_eq!(run.exit, Exit::NotHere);
            assert_ne!(run.said, "");
        }
        assert_eq!(fake.calls(), []);
    }

    #[test]
    fn a_failed_change_is_put_back_and_the_setting_stays_off() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let launcher = launcher(root.path());
        let fake = FakeBackend::new();
        let options = winx::Options::new(launcher.clone(), false, EscapeKey::Shift);
        let third = winx::changes(&options)[2].target.clone();
        fake.fail_next(rf_ledger::FakeOp::Apply, &third);

        let run = call(&paths, Switch::On, Some(&launcher), &fake);
        assert_eq!(run.exit, Exit::Failed);
        assert_ne!(run.said, "");
        // The two it made were put back: the registration is as it was, the shell need not hear.
        assert_eq!(run.notified, 0);
        assert!(!settings::load(paths.config_dir()).settings.replace_explorer);
        for change in winx::changes(&options) {
            assert_eq!(fake.get(&change.target), None, "{change:?}");
        }
    }
}
