//! The resident mode (WINX-04 on Windows, MACX-06 on macOS): the app starts at sign-in, without a
//! window, and waits behind its icon in the tray or the menu bar, so that a folder opened elsewhere
//! shows at once; its last window hides there when it closes (`state::tray`). Off unless the user
//! turns it on (보기 ▸ 설정, or the installer).
//!
//! The start at sign-in ([`change`]) names this executable with [`ARGUMENT`]: a value of the
//! user's `Run` key on Windows, a launch agent of the user on macOS. It is made and put back
//! through the ledger, in the group [`GROUP`], so the clean removal (`--cleanup`) puts it back too.

use std::path::{Path, PathBuf};

use rf_core::{AppPaths, InstallMode, identity};
use rf_ledger::{Change, Ledger, LedgerError, ServiceKind, SystemBackend, Target, Value};

use crate::registration::{self, RegistrationError};

/// The ledger's change group of the start at sign-in.
pub const GROUP: &str = "resident";

/// Whether this system offers the resident mode: Windows and macOS. Elsewhere the settings do not
/// show it.
pub const OFFERED: bool = rf_platform::desktop::RESIDENT;

/// The argument the start at sign-in gives the app: it starts without a window.
pub const ARGUMENT: &str = "--resident";

/// What Windows runs as the user signs in.
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// The longest command line a value of [`RUN_KEY`] may hold, in UTF-16 units.
const LONGEST: usize = 260;

/// Why [`settle`] did not leave the start at sign-in as asked.
#[derive(Debug, thiserror::Error)]
pub enum ResidentError {
    /// The app's own path cannot be registered: it is not Unicode or, for the `Run` key, has a
    /// quote or a `%` in it, or is too long.
    #[error("the app's path cannot be registered: {}", .0.display())]
    ExePath(PathBuf),
    #[error("{0}")]
    Registration(RegistrationError),
}

impl From<RegistrationError> for ResidentError {
    fn from(error: RegistrationError) -> ResidentError {
        ResidentError::Registration(error)
    }
}

/// What the settings can offer of the resident mode, as the start finds it ([`detect`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// It can be turned on, for this executable.
    Ready(PathBuf),
    /// It cannot: a portable copy never changes the system (INST-06), and macOS would not find
    /// an app again that is not where it stays ([`registration::stays`]).
    Blocked,
}

/// What the settings can offer of the resident mode to the app that runs as `exe` with the
/// layout `paths`; `None` where the system does not offer it ([`OFFERED`]), or the system does
/// not say what runs.
pub fn detect(paths: &AppPaths, exe: Option<&Path>) -> Option<Offer> {
    let stays = |exe: &Path| !cfg!(target_os = "macos") || registration::stays(exe);
    OFFERED.then(|| offer(paths.mode(), exe, stays)).flatten()
}

fn offer(
    mode: InstallMode,
    exe: Option<&Path>,
    stays: impl FnOnce(&Path) -> bool,
) -> Option<Offer> {
    if mode == InstallMode::Portable {
        return Some(Offer::Blocked);
    }
    let exe = exe?;
    Some(if stays(exe) {
        Offer::Ready(exe.to_owned())
    } else {
        Offer::Blocked
    })
}

/// The start of `exe` at sign-in, as this system makes one.
pub fn change(exe: &Path) -> Result<Change, ResidentError> {
    if cfg!(target_os = "macos") {
        agent(exe)
    } else {
        run_value(exe)
    }
}

/// The start at sign-in of macOS: the launch agent `<bundle ID>.resident`, which runs `exe` with
/// [`ARGUMENT`].
fn agent(exe: &Path) -> Result<Change, ResidentError> {
    let refused = || ResidentError::ExePath(exe.to_owned());
    let program = Value::Program {
        path: exe.to_str().ok_or_else(refused)?.to_owned(),
        args: vec![ARGUMENT.to_owned()],
    };
    Change::service(ServiceKind::LaunchAgent, &agent_name(), Some(program)).map_err(|_| refused())
}

fn agent_name() -> String {
    format!("{}.{GROUP}", identity::BUNDLE_ID)
}

/// The start at sign-in of Windows: the value [`identity::DATA_DIR_NAME`] of the `Run` key, the
/// command line `"<exe>" --resident`.
fn run_value(exe: &Path) -> Result<Change, ResidentError> {
    let refused = || ResidentError::ExePath(exe.to_owned());
    let path = exe
        .to_str()
        .filter(|path| !path.contains(['"', '%']))
        .ok_or_else(refused)?;
    let command = format!("\"{path}\" {ARGUMENT}");
    if command.encode_utf16().count() > LONGEST {
        return Err(refused());
    }
    Change::registry(RUN_KEY, identity::DATA_DIR_NAME, Some(Value::Str(command)))
        .map_err(|_| refused())
}

/// Has the ledger know of a start at sign-in that the app made and the ledger does not say so,
/// wherever the app was then: the agent of the app's own name, or the app's value of the `Run` key
/// when it runs a program with [`ARGUMENT`].
pub fn adopt(ledger: &mut Ledger) -> Result<(), LedgerError> {
    let left = if cfg!(target_os = "macos") {
        // What it says does not matter: it goes, or gives way to the one asked for.
        Change::service(ServiceKind::LaunchAgent, &agent_name(), None)?
    } else {
        let slot = Target::Registry {
            key: RUN_KEY.to_owned(),
            name: identity::DATA_DIR_NAME.to_owned(),
        };
        let value = ledger.value_of(&slot)?;
        let is_ours = |text: String| text.ends_with(&format!("\" {ARGUMENT}"));
        if !value.as_ref().and_then(Value::text).is_some_and(is_ours) {
            return Ok(());
        }
        Change {
            target: slot,
            value,
        }
    };
    ledger.adopt(GROUP, left, Vec::new())?;
    Ok(())
}

/// Has `exe` start at sign-in, or, with `None`, puts back what was there before: on the
/// ledger of `paths` with `backend`, for a worker thread of the app ([`registration::settle`]).
/// The very start already in place changes nothing; that of another place (the app moved) is put
/// back first.
pub fn settle(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    exe: Option<&Path>,
) -> registration::Settled<ResidentError> {
    registration::settle(paths, backend, GROUP, |ledger| turn(ledger, exe))
}

/// [`settle`] on `ledger`, which the caller has opened.
pub fn turn(ledger: &mut Ledger, exe: Option<&Path>) -> Result<(), ResidentError> {
    adopt(ledger).map_err(RegistrationError::from)?;
    match exe {
        Some(exe) => registration::make(ledger, GROUP, vec![change(exe)?])?,
        None => registration::put_back(ledger, GROUP)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rf_core::{BaseDirs, Os};
    use rf_ledger::{FakeBackend, FakeOp, Target};

    use super::*;
    use crate::settings::EscapeKey;
    use crate::winx;

    const EXE: &str = r"C:\Programs\Finder\finder.exe";

    /// The Windows layout of an app under `root`: pure path logic on every host.
    fn layout(root: &Path, portable: bool) -> AppPaths {
        let exe = root.join("bin").join("app.exe");
        std::fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        if portable {
            std::fs::write(exe.with_file_name(identity::PORTABLE_MARKER), b"").expect("marker");
        }
        let base = BaseDirs {
            home: Some(root.join("home")),
            app_data: Some(root.join("Roaming")),
            local_app_data: Some(root.join("Local")),
            temp: root.join("Temp"),
        };
        AppPaths::resolve(Os::Windows, &exe, &base).expect("the layout")
    }

    /// Where this system has the start at sign-in.
    fn slot() -> Target {
        change(Path::new(EXE)).expect("a change").target
    }

    /// What is there for `exe`.
    fn command(exe: &str) -> Option<Value> {
        change(Path::new(exe)).expect("a change").value
    }

    #[test]
    fn the_login_start_of_macos_is_an_agent_of_the_app() {
        const APP: &str = "/Applications/The Finder.app/Contents/MacOS/finder";
        let made = agent(Path::new(APP)).expect("a change");
        assert_eq!(
            made.target,
            Target::Service {
                service: ServiceKind::LaunchAgent,
                name: format!("{}.resident", identity::BUNDLE_ID),
            }
        );
        let program = Value::Program {
            path: APP.to_owned(),
            args: vec!["--resident".to_owned()],
        };
        assert_eq!(made.value, Some(program));
        assert!(agent(Path::new("")).is_err());
    }

    #[test]
    fn the_login_start_of_windows_is_one_value_of_the_run_key() {
        let made = run_value(Path::new(EXE)).expect("a change");
        let slot = Target::Registry {
            key: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
            name: identity::DATA_DIR_NAME.to_owned(),
        };
        assert_eq!(made.target, slot);
        let command = Value::Str(format!("\"{EXE}\" --resident"));
        assert_eq!(made.value, Some(command));
        // A path a command line cannot hold, or one longer than the system takes.
        for odd in [
            r"C:\100%\%TEMP%\finder.exe".to_owned(),
            "C:\\a\"b\\finder.exe".to_owned(),
            format!(r"C:\{}\finder.exe", "긴".repeat(240)),
        ] {
            let refused = run_value(Path::new(&odd));
            assert!(
                matches!(refused, Err(ResidentError::ExePath(_))),
                "{odd}: {refused:?}"
            );
        }
    }

    #[test]
    fn the_login_start_goes_back_when_turned_off() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        // The File Explorer replacement keeps its own registration through all of it.
        let launcher = root.path().join("rf-open.exe");
        std::fs::write(&launcher, b"").expect("made");
        let options = winx::Options::new(launcher, false, EscapeKey::Shift);
        let replaced = winx::settle(&paths, Box::new(fake.clone()), Some(&options));
        assert!(replaced.result.is_ok());

        // A value another program had put there comes back; an agent has none but the app's.
        let theirs = (!cfg!(target_os = "macos")).then(|| Value::Str("theirs.exe".to_owned()));
        for before in [None, theirs] {
            fake.set(&slot(), before.clone());
            let on = settle(&paths, Box::new(fake.clone()), Some(Path::new(EXE)));
            assert!(on.result.is_ok() && on.changed && on.held);
            assert_eq!(fake.get(&slot()), command(EXE));
            // Again: nothing changes.
            let again = settle(&paths, Box::new(fake.clone()), Some(Path::new(EXE)));
            assert!(again.result.is_ok() && !again.changed && again.held);
            let off = settle(&paths, Box::new(fake.clone()), None);
            assert!(off.result.is_ok() && off.changed && !off.held);
            assert_eq!(fake.get(&slot()), before);
        }
        let ledger = Ledger::open(&paths, Box::new(fake.clone()))
            .expect("opened")
            .0;
        assert!(winx::is_current(&ledger, &options));
        assert!(ledger.entries().iter().all(|entry| entry.group != GROUP));
    }

    /// The app's data folder was deleted, and the ledger with it: the start at sign-in that is
    /// still there is the app's, and goes when it is off, or is made anew when it is on.
    #[test]
    fn a_login_start_the_ledger_has_lost_is_turned_off_too() {
        for left in [EXE, r"D:\Old\finder.exe"] {
            let root = tempfile::tempdir().expect("a temp dir");
            let paths = layout(root.path(), false);
            let fake = FakeBackend::new();
            fake.set(&slot(), command(left));
            let off = settle(&paths, Box::new(fake.clone()), None);
            assert!(off.result.is_ok() && !off.held);
            assert_eq!(fake.get(&slot()), None, "{left}");

            fake.set(&slot(), command(left));
            let on = settle(&paths, Box::new(fake.clone()), Some(Path::new(EXE)));
            assert!(on.result.is_ok() && on.held);
            assert_eq!(fake.get(&slot()), command(EXE), "{left}");
            let off = settle(&paths, Box::new(fake.clone()), None);
            assert!(off.result.is_ok() && !off.held);
            assert_eq!(fake.get(&slot()), None, "{left}");
        }
    }

    #[test]
    fn an_app_that_moved_registers_its_new_place() {
        const MOVED: &str = r"D:\Tools\finder.exe";
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let on = settle(&paths, Box::new(fake.clone()), Some(Path::new(EXE)));
        assert!(on.result.is_ok());
        let moved = settle(&paths, Box::new(fake.clone()), Some(Path::new(MOVED)));
        assert!(moved.result.is_ok() && moved.changed);
        assert_eq!(fake.get(&slot()), command(MOVED));
        let off = settle(&paths, Box::new(fake.clone()), None);
        assert!(off.result.is_ok());
        assert_eq!(fake.get(&slot()), None);
    }

    #[test]
    fn a_failure_or_a_portable_copy_leaves_nothing_in_place() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = layout(root.path(), false);
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        fake.fail_next(FakeOp::Apply, &slot());
        let failed = settle(&paths, Box::new(fake.clone()), Some(Path::new(EXE)));
        assert!(failed.result.is_err() && !failed.held, "{failed:?}");
        assert_eq!(fake.get(&slot()), None);

        let root = tempfile::tempdir().expect("a temp dir");
        let portable = layout(root.path(), true);
        let refused = settle(&portable, Box::new(fake.clone()), Some(Path::new(EXE)));
        assert!(
            matches!(
                refused.result,
                Err(ResidentError::Registration(RegistrationError::Portable))
            ),
            "{refused:?}"
        );
        assert_eq!(fake.get(&slot()), None);
    }

    #[test]
    fn only_an_app_that_stays_where_it_is_can_start_at_sign_in() {
        let exe = Some(Path::new(EXE));
        let ready = Some(Offer::Ready(PathBuf::from(EXE)));
        assert_eq!(offer(InstallMode::Installed, exe, |_| true), ready);
        let blocked = Some(Offer::Blocked);
        assert_eq!(offer(InstallMode::Installed, exe, |_| false), blocked);
        assert_eq!(offer(InstallMode::Portable, exe, |_| true), blocked);
        assert_eq!(offer(InstallMode::Installed, None, |_| true), None);
    }
}
