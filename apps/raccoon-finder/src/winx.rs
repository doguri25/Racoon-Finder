//! `--winx on|off` (WINX-01): puts the app in File Explorer's place for folders, or takes it out
//! of it, with no window ([`crate::switch`]). The installer runs it for its task `winx`
//! ("탐색기 대체 (실험적)").
//!
//! It reads the settings (Win+E도 and the escape key are theirs), makes or puts back the
//! registration through the ledger ([`rf_ui::winx`]), tells the shell, and saves
//! `replace_explorer` once the ledger has the change.

use std::io::Write;
use std::path::Path;

use rf_core::AppPaths;
use rf_ledger::SystemBackend;
use rf_ui::{registration, winx, words};

use crate::switch::{self, Exit, Switch, say};

/// The option, followed by `on` or `off`.
pub const OPTION: &str = "--winx";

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
    let said = switch::Words {
        portable: words::winx_portable,
        failed: words::winx_failed,
    };
    switch::change(paths, backend, said, out, |settings, ledger| {
        let options = match switch {
            Switch::Off => None,
            Switch::On => {
                let launcher = launcher
                    .filter(|launcher| launcher.is_file())
                    .ok_or_else(|| words::winx_no_launcher().to_owned())?;
                Some(winx::Options::new(
                    launcher.to_owned(),
                    settings.win_e,
                    settings.escape_key,
                ))
            }
        };
        // What the call before left, should another program have taken some of it.
        let (dropped, lost) = registration::watch(ledger, winx::GROUP, |ledger| {
            if switch == Switch::On {
                registration::drop_lost(ledger, winx::GROUP)?;
            }
            Ok::<_, registration::RegistrationError>(())
        });
        let (result, changed) = match dropped {
            Ok(()) => winx::turn(ledger, options.as_ref()),
            Err(error) => (Err(error.into()), false),
        };
        if lost || changed {
            notify();
        }
        result.map_err(|error| words::winx_failed(&error.to_string()))?;
        settings.replace_explorer = switch == Switch::On;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;

    use rf_ledger::{FakeBackend, Ledger};
    use rf_ui::instance::InstanceLock;
    use rf_ui::settings::{self, EscapeKey, Settings};

    use super::*;
    use crate::switch::tests::layout;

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
        // Another program took one of the values: all are made again, and the shell is told.
        let lost = winx::changes(&options).remove(0);
        fake.set(&lost.target, None);
        let again = call(&paths, Switch::On, Some(&launcher), &fake);
        assert_eq!((again.exit, again.notified), (Exit::Done, 1));
        assert_eq!(fake.get(&lost.target), lost.value);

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
