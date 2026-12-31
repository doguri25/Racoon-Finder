//! The app in File Explorer's place for folders, and Win+E (WINX-01, WINX-06, WINX-07).
//!
//! On Windows the shell opens a folder, a drive, This PC and the Recycle Bin with the command
//! their class names under `HKEY_CURRENT_USER\Software\Classes`, before the machine's own
//! (variant V2 of the M0 spike: the `open` and `explore` verbs overridden, with an empty
//! `DelegateExecute` so that the shell runs the command instead of Explorer's own handler).
//! The command is the launcher `rf-open` beside the app ([`launcher_beside`]), which hands the
//! folder to the app or, when it cannot, to File Explorer: the folder always opens. Win+E is
//! the `opennewwindow` verb of its class (method A). The `Folder` class is never touched: the
//! shell's virtual folders, Control Panel among them, stay with File Explorer.
//!
//! [`changes`] is that table, a pure function of [`Options`]. Every change goes through the
//! ledger (`rf_ledger`, group [`GROUP`]), which records what each value held before: [`disable`]
//! puts back exactly that, a value another program had put there included, and the clean
//! removal (`--cleanup`) does the same with the whole ledger. A command that runs the launcher is
//! the app's even when the ledger has lost it ([`adopt`]): it goes too, with nothing in its place.

use std::path::{Path, PathBuf};

use rf_core::{AppPaths, InstallMode};
use rf_ledger::{Change, Ledger, LedgerError, RevertReport, SystemBackend, Target, Value};
pub use rf_platform::shell::associations_changed;

use crate::registration::{self, RegistrationError};
use crate::settings::EscapeKey;

/// The ledger's change group of the registration.
pub const GROUP: &str = "winx";

/// Whether this system offers the replacement at all: Windows alone. Elsewhere the settings do
/// not show it, and `--winx` ends with nothing to do.
pub const OFFERED: bool = rf_platform::desktop::REPLACE_EXPLORER;

/// How long the launcher waits for the app, in milliseconds: `--wait-ms` of the registered
/// command. There is no setting for it.
pub const WAIT_MS: u32 = 3000;

/// The name of the launcher's file on Windows, the one system with a registration.
const LAUNCHER: &str = "rf-open.exe";

/// Where the classes of the current user live, under `HKEY_CURRENT_USER`.
const CLASSES: &str = r"Software\Classes";

/// This PC's class (`::{20D04FE0-…}`).
const THIS_PC: &str = "{20D04FE0-3AEA-1069-A2D8-08002B30309D}";
/// The Recycle Bin's class (`::{645FF040-…}`).
const TRASH: &str = "{645FF040-5081-101B-9F08-00AA002F954E}";
/// The class whose `opennewwindow` verb Win+E runs.
const WIN_E: &str = "{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

/// What the registration says: the launcher it runs and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The launcher's executable, a whole path.
    pub launcher: PathBuf,
    /// Win+E opens the app too.
    pub win_e: bool,
    /// The key that, held, sends a folder to File Explorer this once.
    pub escape: EscapeKey,
    /// How long the launcher waits for the app ([`WAIT_MS`]).
    pub wait_ms: u32,
}

impl Options {
    /// The options of the launcher `launcher`, with the wait of [`WAIT_MS`].
    pub fn new(launcher: PathBuf, win_e: bool, escape: EscapeKey) -> Options {
        Options {
            launcher,
            win_e,
            escape,
            wait_ms: WAIT_MS,
        }
    }
}

/// Why [`enable`] did not leave the registration of its options in place.
#[derive(Debug, thiserror::Error)]
pub enum WinxError {
    /// A portable copy never changes the system (INST-06).
    #[error("a portable copy never changes the system")]
    Portable,
    /// The launcher's path cannot be written into a command line: it is not Unicode, or has a
    /// quote or a `%` in it (the shell would read `%1`, `%L` and the like in it as the folder's
    /// path).
    #[error("the launcher's path cannot be registered: {}", .0.display())]
    LauncherPath(PathBuf),
    /// The ledger refused a change or the registry failed. What this call had changed was put
    /// back first.
    #[error("{0}")]
    Ledger(LedgerError),
    /// The registration of other options could not all be put back before the new one, which
    /// was then not made.
    #[error("the earlier registration could not all be put back: {0}")]
    Revert(String),
    /// The launcher is not there any more: the registration of it is not made ([`settle`]).
    #[error("the launcher is not there: {}", .0.display())]
    NoLauncher(PathBuf),
}

impl From<RegistrationError> for WinxError {
    fn from(error: RegistrationError) -> WinxError {
        match error {
            RegistrationError::Portable => WinxError::Portable,
            RegistrationError::Ledger(error) => WinxError::Ledger(error),
            RegistrationError::Revert(what) => WinxError::Revert(what),
        }
    }
}

/// What the settings can offer of the replacement, as the start finds it ([`detect`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Offer {
    /// It can be turned on, with this launcher.
    Ready(PathBuf),
    /// A portable copy never changes the system (INST-06).
    Portable,
    /// The launcher is not beside the app.
    NoLauncher,
}

impl Offer {
    /// Why it cannot be turned on, as the settings' group shows it: 0 it can, 1 a portable
    /// copy, 2 no launcher.
    pub fn blocked(&self) -> i32 {
        match self {
            Offer::Ready(_) => 0,
            Offer::Portable => 1,
            Offer::NoLauncher => 2,
        }
    }
}

/// What the settings can offer of the replacement to the app that runs as `exe` with the layout
/// `paths`; `None` where the system does not offer it ([`OFFERED`]). Looks at the disk (the
/// launcher beside `exe`), so it runs at the start, before the window shows, and not later on
/// the UI thread. With no `exe` there is no launcher.
pub fn detect(paths: &AppPaths, exe: Option<&Path>) -> Option<Offer> {
    OFFERED.then(|| {
        offer(
            paths.mode(),
            exe.map(launcher_beside).filter(|l| l.is_file()),
        )
    })
}

/// [`detect`] once the disk has been looked at: `launcher` is the one there is.
fn offer(mode: InstallMode, launcher: Option<PathBuf>) -> Offer {
    match (mode, launcher) {
        (InstallMode::Portable, _) => Offer::Portable,
        (InstallMode::Installed, Some(launcher)) => Offer::Ready(launcher),
        (InstallMode::Installed, None) => Offer::NoLauncher,
    }
}

/// What a worker's [`settle`] came to: when the group changed, the shell should hear of it
/// ([`associations_changed`]), even when the result is an error.
pub type Settled = registration::Settled<WinxError>;

/// [`turn`] on the ledger of `paths` with `backend`, for a worker thread of the app, one change
/// of the ledger at a time ([`registration::settle`]). A launcher that is not there any more
/// (deleted since the start) is not registered: [`WinxError::NoLauncher`], and nothing changes.
pub fn settle(
    paths: &AppPaths,
    backend: Box<dyn SystemBackend>,
    options: Option<&Options>,
) -> Settled {
    registration::settle(paths, backend, GROUP, |ledger| match options {
        Some(options) if !options.launcher.is_file() => {
            Err(WinxError::NoLauncher(options.launcher.clone()))
        }
        _ => turn(ledger, options).0,
    })
}

/// The launcher beside the app's executable `exe`: `rf-open.exe` on Windows.
pub fn launcher_beside(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("rf-open{}", std::env::consts::EXE_SUFFIX))
}

/// The registration of `options`, in order: for each key its default value (the command) and
/// an empty `DelegateExecute`.
///
/// | key under `HKCU\Software\Classes` | command |
/// |---|---|
/// | `Directory\shell\open\command`, `…\explore\command` | `"<launcher>" --escape <k> --wait-ms <n> "%1"` |
/// | `Drive\shell\open\command`, `…\explore\command` | the same |
/// | `CLSID\{20D04FE0-…}\shell\open\command` (This PC) | `"<launcher>" --escape <k> --place this-pc` |
/// | `CLSID\{645FF040-…}\shell\open\command` (Recycle Bin) | `"<launcher>" --escape <k> --place trash` |
/// | with `win_e`, `CLSID\{52205fd8-…}\shell\opennewwindow\command` | `"<launcher>" --escape <k> --wine` |
pub fn changes(options: &Options) -> Vec<Change> {
    changes_under(CLASSES, options)
}

/// [`changes`] with the classes under `base` instead of `Software\Classes`: the Windows test
/// writes the same table under a key of its own.
fn changes_under(base: &str, options: &Options) -> Vec<Change> {
    let launcher = format!("\"{}\"", options.launcher.to_string_lossy());
    let escape = options.escape.arg();
    let folder = format!(
        "{launcher} --escape {escape} --wait-ms {} \"%1\"",
        options.wait_ms
    );
    let place = |name: &str| format!("{launcher} --escape {escape} --place {name}");
    let mut keys = vec![
        (r"Directory\shell\open\command".to_owned(), folder.clone()),
        (
            r"Directory\shell\explore\command".to_owned(),
            folder.clone(),
        ),
        (r"Drive\shell\open\command".to_owned(), folder.clone()),
        (r"Drive\shell\explore\command".to_owned(), folder),
        (
            format!(r"CLSID\{THIS_PC}\shell\open\command"),
            place("this-pc"),
        ),
        (format!(r"CLSID\{TRASH}\shell\open\command"), place("trash")),
    ];
    if options.win_e {
        keys.push((
            format!(r"CLSID\{WIN_E}\shell\opennewwindow\command"),
            format!("{launcher} --escape {escape} --wine"),
        ));
    }
    keys.into_iter()
        .flat_map(|(key, command)| {
            let key = format!(r"HKCU\{base}\{key}");
            [
                registry(&key, "", command),
                registry(&key, "DelegateExecute", String::new()),
            ]
        })
        .collect()
}

/// A string value of the table.
fn registry(key: &str, name: &str, value: String) -> Change {
    Change::registry(key, name, Some(Value::Str(value)))
        .expect("the table's keys are HKEY_CURRENT_USER keys and its values are strings")
}

/// Makes the registration of `options` the one in place, through the ledger.
///
/// Whole or not at all ([`registration::make`]): the registration of these very options already
/// in place changes nothing, another one (Win+E on before and off now, a launcher that moved) is
/// put back first, and one that fails part-way is put back. A portable copy is refused
/// ([`WinxError::Portable`]) and nothing is touched.
pub fn enable(ledger: &mut Ledger, options: &Options) -> Result<(), WinxError> {
    enable_under(ledger, CLASSES, options)
}

/// [`enable`] with the table of [`changes_under`] `base`.
fn enable_under(ledger: &mut Ledger, base: &str, options: &Options) -> Result<(), WinxError> {
    if options
        .launcher
        .to_str()
        .is_none_or(|launcher| launcher.contains(['"', '%']))
    {
        return Err(WinxError::LauncherPath(options.launcher.clone()));
    }
    let table = changes_under(base, options);
    Ok(registration::make(ledger, GROUP, table)?)
}

/// Puts back what the registration replaced, whatever its options, and drops it from the
/// ledger. A portable copy has nothing to put back.
pub fn disable(ledger: &mut Ledger) -> RevertReport {
    ledger.revert_group(GROUP)
}

/// Has the ledger know of a registration that the app made and the ledger does not say so, whatever
/// its options and wherever the app was then.
pub fn adopt(ledger: &mut Ledger) -> Result<(), LedgerError> {
    adopt_under(ledger, CLASSES)
}

/// [`adopt`] with the table of [`changes_under`] `base`.
fn adopt_under(ledger: &mut Ledger, base: &str) -> Result<(), LedgerError> {
    // Of the whole table, where it would be.
    let whole = Options::new(PathBuf::from(LAUNCHER), true, EscapeKey::Shift);
    let table = changes_under(base, &whole);
    // Each command, and the value that has the shell run it.
    let (pairs, _) = table.as_chunks::<2>();
    for [command, delegate] in pairs {
        let live = ledger.value_of(&command.target)?;
        if !live
            .as_ref()
            .and_then(Value::text)
            .is_some_and(|text| runs_launcher(&text))
        {
            continue;
        }
        let ours = Change {
            target: command.target.clone(),
            value: live,
        };
        if ledger.adopt(GROUP, ours, keys_below(base, &command.target))? {
            ledger.adopt(GROUP, delegate.clone(), Vec::new())?;
        }
    }
    Ok(())
}

/// Whether `command` is one of the table's: it runs a launcher, whatever its folder, with the
/// argument that every command of [`changes_under`] gives first.
fn runs_launcher(command: &str) -> bool {
    command
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
        .is_some_and(|(program, arguments)| {
            program.ends_with(LAUNCHER) && arguments.starts_with(" --escape ")
        })
}

/// The registry keys below the classes under `base` down to the key of `target`: those that the
/// registration may have made on the way.
fn keys_below(base: &str, target: &Target) -> Vec<String> {
    let Target::Registry { key, .. } = target else {
        return Vec::new();
    };
    let classes = format!(r"HKCU\{base}\");
    let Some(below) = key.strip_prefix(&classes) else {
        return Vec::new();
    };
    let ends = below.match_indices('\\').map(|(end, _)| end);
    ends.chain([below.len()])
        .map(|end| format!("{classes}{}", &below[..end]))
        .collect()
}

/// Makes the registration of `options` the one in place ([`enable`]), or puts it back for
/// `None` ([`disable`], where an entry that could not be put back is [`WinxError::Revert`]).
/// Also says whether the ledger's group changed: then the shell should hear of it
/// ([`associations_changed`]), even when the result is an error.
pub fn turn(ledger: &mut Ledger, options: Option<&Options>) -> (Result<(), WinxError>, bool) {
    if let Err(error) = adopt(ledger) {
        return (Err(RegistrationError::from(error).into()), false);
    }
    registration::watch(ledger, GROUP, |ledger| match options {
        Some(options) => enable(ledger, options),
        None => Ok(registration::put_back(ledger, GROUP)?),
    })
}

/// Whether the ledger holds the registration of `options` and nothing else in its group: each
/// change of [`changes`] made, and no other. False for the same table with another launcher (the
/// app moved) or other options.
pub fn is_current(ledger: &Ledger, options: &Options) -> bool {
    registration::holds(ledger, GROUP, &changes(options))
}

#[cfg(test)]
mod tests {
    use rf_core::{AppPaths, BaseDirs, Os};
    use rf_ledger::change::hkcu_subkey;
    use rf_ledger::{FakeBackend, FakeOp, Target};

    use super::*;

    /// A launcher where an installed app would have it, with no product name in it.
    const INSTALLED: &str = r"C:\Program Files\Finder\rf-open.exe";

    fn options(win_e: bool) -> Options {
        Options::new(PathBuf::from(INSTALLED), win_e, EscapeKey::Shift)
    }

    /// The Windows layout of an installed app under `root`: pure path logic on every host.
    fn installed(root: &Path) -> AppPaths {
        let exe = root.join("bin").join("app.exe");
        std::fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        let base = BaseDirs {
            home: Some(root.join("home")),
            app_data: Some(root.join("Roaming")),
            local_app_data: Some(root.join("Local")),
            temp: root.join("Temp"),
        };
        AppPaths::resolve(Os::Windows, &exe, &base).expect("the layout")
    }

    fn open(paths: &AppPaths, fake: &FakeBackend) -> Ledger {
        Ledger::open(paths, Box::new(fake.clone()))
            .expect("opened")
            .0
    }

    fn target(key: &str, name: &str) -> Target {
        Target::Registry {
            key: format!(r"HKCU\Software\Classes\{key}"),
            name: name.to_owned(),
        }
    }

    /// The live value of a string slot, as the fake reads it back.
    #[expect(clippy::unnecessary_wraps, reason = "it mirrors `Change::value`")]
    fn text(value: &str) -> Option<Value> {
        Some(Value::Str(value.to_owned()))
    }

    #[test]
    fn the_registration_is_the_table() {
        const FOLDER: &str =
            r#""C:\Program Files\Finder\rf-open.exe" --escape ctrl --wait-ms 3000 "%1""#;
        const THIS_PC: &str =
            r#""C:\Program Files\Finder\rf-open.exe" --escape ctrl --place this-pc"#;
        const TRASH: &str = r#""C:\Program Files\Finder\rf-open.exe" --escape ctrl --place trash"#;
        const WIN_E: &str = r#""C:\Program Files\Finder\rf-open.exe" --escape ctrl --wine"#;
        let table: [(&str, &str); 7] = [
            (r"Directory\shell\open\command", FOLDER),
            (r"Directory\shell\explore\command", FOLDER),
            (r"Drive\shell\open\command", FOLDER),
            (r"Drive\shell\explore\command", FOLDER),
            (
                r"CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\open\command",
                THIS_PC,
            ),
            (
                r"CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open\command",
                TRASH,
            ),
            (
                r"CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command",
                WIN_E,
            ),
        ];
        for win_e in [true, false] {
            let options = Options {
                escape: EscapeKey::Ctrl,
                ..options(win_e)
            };
            assert_eq!(options.wait_ms, 3000);
            let rows = if win_e { &table[..] } else { &table[..6] };
            let expected: Vec<Change> = rows
                .iter()
                .flat_map(|&(key, command)| {
                    [
                        Change {
                            target: target(key, ""),
                            value: text(command),
                        },
                        Change {
                            target: target(key, "DelegateExecute"),
                            value: text(""),
                        },
                    ]
                })
                .collect();
            let changes = changes(&options);
            assert_eq!(changes, expected, "win_e {win_e}");
            for change in &changes {
                let Target::Registry { key, .. } = &change.target else {
                    panic!("not a registry value: {change:?}");
                };
                assert!(hkcu_subkey(key).is_ok(), "{key}");
                assert!(!key.contains(r"\Folder\"), "{key}");
            }
        }
        // The escape key is the launcher's word for it.
        let none = Options {
            escape: EscapeKey::None,
            ..options(false)
        };
        assert_eq!(
            changes(&none)[0].value,
            text(r#""C:\Program Files\Finder\rf-open.exe" --escape none --wait-ms 3000 "%1""#)
        );
    }

    /// The app's data folder was deleted, and the ledger with it: the commands that run the
    /// launcher are the app's, and go when the replacement is off; another program's stay.
    #[test]
    fn a_registration_the_ledger_has_lost_is_turned_off_too() {
        let old = Options::new(PathBuf::from(r"D:\Old\rf-open.exe"), true, EscapeKey::Ctrl);
        let theirs = Some(Value::Str(r#""C:\Other\files.exe" "%1""#.to_owned()));
        let drive = target(r"Drive\shell\open\command", "");
        for wanted in [None, Some(options(false))] {
            let dir = tempfile::tempdir().expect("a temp dir");
            let fake = FakeBackend::new();
            for change in changes(&old) {
                fake.set(&change.target, change.value);
            }
            fake.set(&drive, theirs.clone());
            fake.set(
                &target(r"Drive\shell\open\command", "DelegateExecute"),
                None,
            );
            let (mut ledger, _) =
                Ledger::open(&installed(dir.path()), Box::new(fake.clone())).expect("opened");
            let (result, _) = turn(&mut ledger, wanted.as_ref());
            assert!(result.is_ok(), "{result:?}");
            if let Some(wanted) = &wanted {
                assert!(is_current(&ledger, wanted));
                assert!(turn(&mut ledger, None).0.is_ok());
            }
            assert_eq!(ledger.entries(), []);
            assert_eq!(fake.get(&drive), theirs);
            for change in changes(&old) {
                let left = fake.get(&change.target);
                assert!(change.target == drive || left.is_none(), "{change:?}");
            }
        }
        assert_eq!(
            keys_below(CLASSES, &target(r"Directory\shell\open\command", "")),
            [
                r"HKCU\Software\Classes\Directory",
                r"HKCU\Software\Classes\Directory\shell",
                r"HKCU\Software\Classes\Directory\shell\open",
                r"HKCU\Software\Classes\Directory\shell\open\command",
            ]
        );
    }

    /// What the ledger had lost and the call took in and put back is a change too: the shell hears
    /// of it, and the user that something went back.
    #[test]
    fn a_lost_registration_that_goes_back_is_told_as_a_change() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let paths = installed(dir.path());
        paths.ensure_dirs().expect("folders");
        let fake = FakeBackend::new();
        let lost = options(true);
        for change in changes(&lost) {
            fake.set(&change.target, change.value);
        }
        let settled = settle(&paths, Box::new(fake.clone()), None);
        assert!(settled.result.is_ok(), "{settled:?}");
        assert!(settled.changed && !settled.held);
        for change in changes(&lost) {
            assert_eq!(fake.get(&change.target), None, "{change:?}");
        }
        let settled = settle(&paths, Box::new(fake), None);
        assert!(settled.result.is_ok() && !settled.changed && !settled.held);
    }

    #[test]
    fn turning_the_replacement_off_restores_what_was_there() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let paths = installed(dir.path());
        let fake = FakeBackend::new();
        let open_command = target(r"Directory\shell\open\command", "");
        let win_e_key = r"CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command";
        let win_e_command = target(win_e_key, "");
        // Another program's values, there before the replacement.
        fake.set(&open_command, text("theirs.exe \"%1\""));
        fake.set(&win_e_command, text("their Win+E"));
        let mut ledger = open(&paths, &fake);
        let on = options(true);
        assert!(!is_current(&ledger, &on));

        enable(&mut ledger, &on).expect("enabled");
        assert!(is_current(&ledger, &on));
        assert_eq!(ledger.entries().len(), 14);
        for change in changes(&on) {
            assert_eq!(fake.get(&change.target), change.value, "{change:?}");
        }

        // Twice: nothing more is recorded, and the system is not even asked.
        let calls = fake.calls().len();
        enable(&mut ledger, &on).expect("enabled again");
        assert_eq!(ledger.entries().len(), 14);
        assert_eq!(fake.calls().len(), calls);

        // Win+E off: only its key is back as it was; the rest stays the app's.
        let off = options(false);
        enable(&mut ledger, &off).expect("Win+E off");
        assert!(is_current(&ledger, &off) && !is_current(&ledger, &on));
        assert_eq!(ledger.entries().len(), 12);
        assert_eq!(fake.get(&win_e_command), text("their Win+E"));
        assert_eq!(fake.get(&target(win_e_key, "DelegateExecute")), None);
        assert_eq!(fake.get(&open_command), changes(&off)[0].value);
        // And on again: the Win+E key is the app's once more.
        enable(&mut ledger, &on).expect("Win+E on");
        assert_eq!(fake.get(&win_e_command), changes(&on)[12].value);

        // A launcher that moved: the table is the new one, and its before-states are still the
        // other program's values.
        let moved = Options {
            launcher: PathBuf::from(r"D:\Finder\rf-open.exe"),
            ..options(true)
        };
        assert!(!is_current(&ledger, &moved));
        enable(&mut ledger, &moved).expect("moved");
        assert!(is_current(&ledger, &moved));
        assert_eq!(ledger.entries().len(), 14);

        // Off: everything is as it was before the first, the other program's values too.
        let report = disable(&mut ledger);
        assert!(
            report.is_clean() && report.reverted.len() == 14,
            "{report:?}"
        );
        assert_eq!(ledger.entries(), []);
        assert_eq!(fake.get(&open_command), text("theirs.exe \"%1\""));
        assert_eq!(fake.get(&win_e_command), text("their Win+E"));
        for change in changes(&moved) {
            if change.target != open_command && change.target != win_e_command {
                assert_eq!(fake.get(&change.target), None, "{change:?}");
            }
        }
        assert!(!is_current(&ledger, &moved));
    }

    #[test]
    fn a_change_that_fails_part_way_puts_back_what_was_made() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let paths = installed(dir.path());
        let fake = FakeBackend::new();
        let open_command = target(r"Directory\shell\open\command", "");
        fake.set(&open_command, text("theirs.exe \"%1\""));
        let mut ledger = open(&paths, &fake);
        // The fifth of the fourteen.
        fake.fail_next(FakeOp::Apply, &target(r"Drive\shell\open\command", ""));

        let error = enable(&mut ledger, &options(true)).expect_err("failed");
        assert!(matches!(error, WinxError::Ledger(_)), "{error:?}");
        assert_eq!(ledger.entries(), []);
        assert_eq!(fake.get(&open_command), text("theirs.exe \"%1\""));
        for change in changes(&options(true)).into_iter().skip(1) {
            assert_eq!(fake.get(&change.target), None, "{change:?}");
        }
        // The next try makes it whole.
        enable(&mut ledger, &options(true)).expect("enabled");
        assert!(is_current(&ledger, &options(true)));
    }

    #[test]
    fn a_portable_copy_or_a_launcher_path_the_shell_cannot_take_changes_nothing() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let exe = dir.path().join("portable").join("app.exe");
        std::fs::create_dir_all(exe.parent().expect("a folder")).expect("made");
        std::fs::write(exe.with_file_name(rf_core::identity::PORTABLE_MARKER), b"")
            .expect("marker");
        let base = BaseDirs {
            home: Some(dir.path().join("home")),
            app_data: Some(dir.path().join("Roaming")),
            local_app_data: Some(dir.path().join("Local")),
            temp: dir.path().join("Temp"),
        };
        let paths = AppPaths::resolve(Os::Windows, &exe, &base).expect("the layout");
        let fake = FakeBackend::new();
        let mut ledger = open(&paths, &fake);
        let error = enable(&mut ledger, &options(true)).expect_err("refused");
        assert!(matches!(error, WinxError::Portable), "{error:?}");
        assert_eq!(disable(&mut ledger).reverted, []);
        assert_eq!(fake.calls(), []);

        let installed_dir = tempfile::tempdir().expect("a temp dir");
        let mut ledger = open(&installed(installed_dir.path()), &fake);
        let quoted = Options {
            launcher: PathBuf::from(r#"C:\a"b\rf-open.exe"#),
            ..options(false)
        };
        let error = enable(&mut ledger, &quoted).expect_err("refused");
        assert!(matches!(error, WinxError::LauncherPath(_)), "{error:?}");
        // A `%` would have the shell put the folder's path into the launcher's.
        let percent = Options {
            launcher: PathBuf::from(r"D:\Tools%1\rf-open.exe"),
            ..options(false)
        };
        let error = enable(&mut ledger, &percent).expect_err("refused");
        assert!(matches!(error, WinxError::LauncherPath(_)), "{error:?}");
        assert_eq!(fake.calls(), []);
        assert_eq!(ledger.entries(), []);
    }

    #[test]
    fn a_turn_says_whether_the_registration_changed() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let fake = FakeBackend::new();
        let mut ledger = open(&installed(dir.path()), &fake);
        let on = options(true);
        let (result, changed) = turn(&mut ledger, Some(&on));
        assert!(result.is_ok() && changed);
        let (result, changed) = turn(&mut ledger, Some(&on));
        assert!(result.is_ok() && !changed);
        let (result, changed) = turn(&mut ledger, Some(&options(false)));
        assert!(result.is_ok() && changed);
        let (result, changed) = turn(&mut ledger, None);
        assert!(result.is_ok() && changed);
        assert_eq!(ledger.entries(), []);
        let (result, changed) = turn(&mut ledger, None);
        assert!(result.is_ok() && !changed);
        // A put-back that fails says so, and leaves the entry for the next try.
        let (result, _) = turn(&mut ledger, Some(&on));
        assert!(result.is_ok());
        fake.fail_next(FakeOp::Restore, &changes(&on)[13].target);
        let (result, changed) = turn(&mut ledger, None);
        assert!(matches!(result, Err(WinxError::Revert(_))), "{result:?}");
        assert!(changed);
        assert_eq!(ledger.entries().len(), 1);
        let (result, _) = turn(&mut ledger, None);
        assert!(result.is_ok());
        assert_eq!(ledger.entries(), []);
    }

    #[test]
    fn the_start_finds_what_it_can_offer_and_a_worker_settles_it() {
        let launcher = PathBuf::from(INSTALLED);
        assert_eq!(
            offer(InstallMode::Installed, Some(launcher.clone())),
            Offer::Ready(launcher.clone())
        );
        assert_eq!(offer(InstallMode::Installed, None), Offer::NoLauncher);
        assert_eq!(
            offer(InstallMode::Portable, Some(launcher)),
            Offer::Portable
        );
        assert_eq!(
            [
                Offer::Ready(PathBuf::new()),
                Offer::Portable,
                Offer::NoLauncher
            ]
            .map(|o| o.blocked()),
            [0, 1, 2]
        );
        let dir = tempfile::tempdir().expect("a temp dir");
        let paths = installed(dir.path());
        let exe = dir.path().join("bin").join("app.exe");
        assert_eq!(detect(&paths, None), OFFERED.then_some(Offer::NoLauncher));
        std::fs::write(launcher_beside(&exe), b"").expect("made");
        assert_eq!(
            detect(&paths, Some(&exe)),
            OFFERED.then(|| Offer::Ready(launcher_beside(&exe)))
        );

        let fake = FakeBackend::new();
        let here = Options::new(launcher_beside(&exe), true, EscapeKey::Shift);
        let settled = settle(&paths, Box::new(fake.clone()), Some(&here));
        assert!(settled.result.is_ok() && settled.changed && settled.held);
        // The ledger file has it: the next worker finds it in place.
        let settled = settle(&paths, Box::new(fake.clone()), Some(&here));
        assert!(settled.result.is_ok() && !settled.changed && settled.held);
        // A launcher gone since the start is not registered, and what is in place stays.
        let gone = Options {
            win_e: false,
            ..options(true)
        };
        let calls = fake.calls().len();
        let settled = settle(&paths, Box::new(fake.clone()), Some(&gone));
        assert!(
            matches!(settled.result, Err(WinxError::NoLauncher(_))),
            "{settled:?}"
        );
        assert!(!settled.changed && settled.held);
        assert_eq!(fake.calls().len(), calls);
        let settled = settle(&paths, Box::new(fake.clone()), None);
        assert!(settled.result.is_ok() && settled.changed && !settled.held);
        for change in changes(&here) {
            assert_eq!(fake.get(&change.target), None, "{change:?}");
        }
        // Off needs no launcher, and with nothing in place nothing changes.
        let settled = settle(&paths, Box::new(fake.clone()), None);
        assert!(settled.result.is_ok() && !settled.changed && !settled.held);
    }

    #[test]
    fn the_launcher_is_beside_the_app() {
        let exe = Path::new("bin").join(format!("app{}", std::env::consts::EXE_SUFFIX));
        assert_eq!(
            launcher_beside(&exe),
            Path::new("bin").join(format!("rf-open{}", std::env::consts::EXE_SUFFIX))
        );
    }

    /// The table in the real registry, under `HKCU\Software\<DATA_DIR_NAME>Test-winx` and
    /// nowhere else: never the real `Software\Classes`.
    #[cfg(windows)]
    mod registry {
        use rf_core::identity::DATA_DIR_NAME;
        use rf_ledger::os_backend;

        use super::*;

        /// Puts back what the test's ledger recorded when the test ends, pass or fail, and
        /// with it the test's key, which the ledger created. Armed only after the test has seen
        /// that the key did not exist.
        struct Cleanup {
            paths: AppPaths,
            _dir: tempfile::TempDir,
        }

        impl Cleanup {
            fn arm(root: &str) -> Cleanup {
                let key = format!(r"HKCU\{root}");
                let probe = Change::registry(&key, "probe", Some(Value::U32(0))).expect("a change");
                let before = os_backend().capture(&probe).expect("read");
                assert!(
                    before.created_keys.contains(&key),
                    r"stale {key}: delete it and rerun"
                );
                let dir = tempfile::tempdir().expect("a temp dir");
                Cleanup {
                    paths: installed(dir.path()),
                    _dir: dir,
                }
            }

            /// Whether the test's key is gone.
            fn gone(root: &str) -> bool {
                let key = format!(r"HKCU\{root}");
                let probe = Change::registry(&key, "probe", Some(Value::U32(0))).expect("a change");
                os_backend()
                    .capture(&probe)
                    .is_ok_and(|before| before.created_keys.contains(&key))
            }
        }

        impl Drop for Cleanup {
            fn drop(&mut self) {
                if let Ok((mut ledger, _)) = Ledger::open(&self.paths, os_backend()) {
                    let _ = ledger.revert_all();
                }
            }
        }

        #[test]
        fn the_table_goes_into_the_registry_and_comes_back_out() {
            let root = format!(r"Software\{DATA_DIR_NAME}Test-winx");
            let cleanup = Cleanup::arm(&root);
            let (mut ledger, _) = Ledger::open(&cleanup.paths, os_backend()).expect("opened");
            let on = options(true);
            enable_under(&mut ledger, &root, &on).expect("enabled");
            let mut backend = os_backend();
            for change in changes_under(&root, &on) {
                assert!(backend.is_applied(&change).expect("read"), "{change:?}");
            }
            let count = ledger.entries().len();
            enable_under(&mut ledger, &root, &on).expect("enabled again");
            assert_eq!(ledger.entries().len(), count);

            let off = options(false);
            enable_under(&mut ledger, &root, &off).expect("Win+E off");
            let win_e = changes_under(&root, &on).pop().expect("a change");
            assert!(!backend.is_applied(&win_e).expect("read"));

            let report = disable(&mut ledger);
            assert!(report.is_clean(), "{report:?}");
            assert_eq!(ledger.entries(), []);
            assert!(Cleanup::gone(&root), r"HKCU\{root} still exists");

            // Again, and the ledger's file is lost: another ledger learns what is there from the
            // registry itself, and takes it all away.
            enable_under(&mut ledger, &root, &on).expect("registered");
            std::fs::remove_file(Ledger::file_path(&cleanup.paths)).expect("lost");
            let (mut ledger, _) = Ledger::open(&cleanup.paths, os_backend()).expect("opened");
            assert_eq!(ledger.entries(), []);
            adopt_under(&mut ledger, &root).expect("taken in");
            assert_eq!(ledger.entries().len(), count);
            let report = disable(&mut ledger);
            assert!(report.is_clean(), "{report:?}");
            // Nothing is left below the classes' own key, which goes only when it is empty.
            let key = format!(r"HKCU\{root}");
            let probe = Change::registry(&key, "probe", None).expect("a change");
            let before = rf_ledger::change::Before {
                value: None,
                created_keys: vec![key],
            };
            backend.restore(&probe, &before).expect("removed");
            assert!(Cleanup::gone(&root), r"HKCU\{root} still exists");
        }
    }
}
