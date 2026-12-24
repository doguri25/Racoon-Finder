//! `--resident-setting on|off` (WINX-04, MACX-06): has the app start at sign-in and stay in the tray
//! or the menu bar, or no more, with no window ([`crate::switch`]). The installer of Windows runs it
//! for its task `resident`.
//!
//! The start at sign-in is made and put back through the ledger ([`rf_ui::resident`]); `resident`
//! is saved in the settings once the ledger has it.

use std::io::Write;
use std::path::Path;

use rf_core::AppPaths;
use rf_ledger::SystemBackend;
use rf_ui::{registration, resident, words};

use crate::switch::{self, Exit, Switch, say};

/// The option, followed by `on` or `off`.
pub const OPTION: &str = "--resident-setting";

/// Runs `switch` for the app on this machine, saying a failure to `out`.
pub fn run(switch: Switch, out: &mut dyn Write) -> Exit {
    if !resident::OFFERED {
        say(out, words::resident_not_here());
        return Exit::NotHere;
    }
    let paths = match AppPaths::detect() {
        Ok(paths) => paths,
        Err(error) => {
            say(out, &words::no_app_folders(error.kind()));
            return Exit::Failed;
        }
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => {
            say(out, &words::resident_failed(&error.to_string()));
            return Exit::Failed;
        }
    };
    let offer = resident::detect(&paths, Some(&exe));
    if switch == Switch::On && offer == Some(resident::Offer::Blocked) {
        say(out, words::resident_blocked());
        return Exit::NotHere;
    }
    switch_with(&paths, switch, &exe, rf_ledger::os_backend(), out)
}

/// [`run`] for the folders `paths`, the app's executable `exe` and the system `backend`, which
/// the tests make fakes.
pub fn switch_with(
    paths: &AppPaths,
    switch: Switch,
    exe: &Path,
    backend: Box<dyn SystemBackend>,
    out: &mut dyn Write,
) -> Exit {
    let said = switch::Words {
        portable: words::resident_blocked,
        failed: words::resident_failed,
    };
    switch::change(paths, backend, said, out, |settings, ledger| {
        if switch == Switch::On {
            registration::drop_lost(ledger, resident::GROUP)
                .map_err(|error| words::resident_failed(&error.to_string()))?;
        }
        resident::turn(ledger, (switch == Switch::On).then_some(exe))
            .map_err(|error| words::resident_failed(&error.to_string()))?;
        settings.resident = switch == Switch::On;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use rf_ledger::{Change, FakeBackend, FakeOp, Ledger};
    use rf_ui::instance::InstanceLock;
    use rf_ui::settings::{self, Settings};

    use super::*;
    use crate::switch::tests::layout;

    const EXE: &str = r"C:\Programs\Finder\finder.exe";

    fn call(paths: &AppPaths, how: Switch, fake: &FakeBackend) -> (Exit, String) {
        let mut out = Vec::new();
        let exit = switch_with(paths, how, Path::new(EXE), Box::new(fake.clone()), &mut out);
        (exit, String::from_utf8(out).expect("text"))
    }

    /// The start at sign-in of `exe`, where this system has it.
    fn start_of(exe: &str) -> Change {
        resident::change(Path::new(exe)).expect("a change")
    }

    fn is_on(paths: &AppPaths) -> bool {
        settings::load(paths.config_dir()).settings.resident
    }

    #[test]
    fn on_and_off_change_the_start_at_sign_in_and_the_setting_and_say_nothing() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let kept = Settings {
            replace_explorer: true,
            ..Settings::default()
        };
        kept.save(paths.config_dir()).expect("saved");
        let fake = FakeBackend::new();
        let slot = start_of(EXE).target;

        assert_eq!(call(&paths, Switch::On, &fake), (Exit::Done, String::new()));
        assert!(is_on(&paths));
        assert_eq!(fake.get(&slot), start_of(EXE).value);
        // The other settings stay.
        let settings = settings::load(paths.config_dir()).settings;
        assert!(settings.replace_explorer);

        assert_eq!(
            call(&paths, Switch::Off, &fake),
            (Exit::Done, String::new())
        );
        assert!(!is_on(&paths));
        assert_eq!(fake.get(&slot), None);
        let ledger = Ledger::open(&paths, Box::new(fake.clone()))
            .expect("opened")
            .0;
        assert_eq!(ledger.entries(), []);
    }

    #[test]
    fn a_running_app_or_a_portable_copy_changes_nothing() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let held = InstanceLock::acquire(paths.data_dir()).expect("the lock");
        let (exit, said) = call(&paths, Switch::On, &fake);
        assert_eq!(exit, Exit::Running);
        assert_ne!(said, "");
        drop(held);
        assert!(!paths.config_dir().join(settings::FILE_NAME).exists());

        let root = tempfile::tempdir().expect("a temp dir");
        let portable = layout(root.path(), true);
        for how in [Switch::On, Switch::Off] {
            let (exit, said) = call(&portable, how, &fake);
            assert_eq!(exit, Exit::NotHere);
            assert_ne!(said, "");
        }
        assert_eq!(fake.calls(), []);
    }

    /// Another program took the value away: the ledger still has it, and the user (or the
    /// installer) asks for it again.
    #[test]
    fn on_makes_what_was_deleted_outside_the_app_again() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let made = start_of(EXE);
        assert_eq!(call(&paths, Switch::On, &fake).0, Exit::Done);
        for outside in [None, start_of("other.exe").value] {
            fake.set(&made.target, outside);
            assert_eq!(call(&paths, Switch::On, &fake), (Exit::Done, String::new()));
            assert_eq!(fake.get(&made.target), made.value);
        }
    }

    /// The settings cannot be written: the system is left as it was.
    #[test]
    fn a_setting_that_cannot_be_saved_changes_nothing() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let slot = start_of(EXE).target;
        let in_the_way = settings::FILE.temp_path(paths.config_dir());
        std::fs::create_dir_all(&in_the_way).expect("a folder");
        let (exit, said) = call(&paths, Switch::On, &fake);
        assert_eq!(exit, Exit::Failed);
        assert_ne!(said, "");
        assert_eq!(fake.get(&slot), None);

        std::fs::remove_dir(&in_the_way).expect("gone");
        assert_eq!(call(&paths, Switch::On, &fake).0, Exit::Done);
        std::fs::create_dir(&in_the_way).expect("a folder");
        assert_eq!(call(&paths, Switch::Off, &fake).0, Exit::Failed);
        assert!(is_on(&paths));
        assert_ne!(fake.get(&slot), None);
    }

    #[test]
    fn a_failed_change_leaves_the_setting_off() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let slot = start_of(EXE).target;
        fake.fail_next(FakeOp::Apply, &slot);
        let (exit, said) = call(&paths, Switch::On, &fake);
        assert_eq!(exit, Exit::Failed);
        assert_ne!(said, "");
        assert!(!is_on(&paths));
        assert_eq!(fake.get(&slot), None);
    }
}
