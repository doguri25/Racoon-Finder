//! The Windows installer's script (the one `.iss` file in `installer/windows`): before the
//! uninstaller deletes the launcher, it reads the File Explorer replacement's keys, which must be
//! the ones [`rf_ui::winx::changes`] writes; and during an update, Setup waits for the mutex the
//! installed app holds, which must be [`RUNNING_MUTEX`]. These tests hold the script to the app.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rf_core::identity::RUNNING_MUTEX;
use rf_ledger::Target;
use rf_ui::settings::EscapeKey;
use rf_ui::winx::{self, Options};

/// The text of the installer's script, found by its extension.
fn script() -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/windows");
    let scripts: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "iss"))
        .collect();
    assert_eq!(scripts.len(), 1, "one .iss in {}", dir.display());
    fs::read_to_string(&scripts[0]).unwrap()
}

/// What the script's `[Code]` passes to `KeyRunsLauncher`, the keys under
/// `HKEY_CURRENT_USER\Software\Classes` it reads.
fn keys_read(script: &str) -> BTreeSet<&str> {
    script
        .split("KeyRunsLauncher('")
        .skip(1)
        .map(|rest| &rest[..rest.find('\'').expect("the key's quote ends")])
        .collect()
}

#[test]
fn the_uninstaller_reads_every_key_the_replacement_writes() {
    let options = Options::new(
        PathBuf::from(r"C:\Programs\App\rf-open.exe"),
        true,
        EscapeKey::Shift,
    );
    let written: BTreeSet<String> = winx::changes(&options)
        .into_iter()
        .filter_map(|change| match change.target {
            Target::Registry { key, .. } => Some(
                key.strip_prefix(r"HKCU\Software\Classes\")
                    .expect("the replacement writes under HKCU\\Software\\Classes")
                    .to_owned(),
            ),
            _ => None,
        })
        .collect();
    let script = script();
    let read: BTreeSet<String> = keys_read(&script).into_iter().map(str::to_owned).collect();
    assert_eq!(written.len(), 7, "six keys and Win+E's");
    assert_eq!(read, written);
}

#[test]
fn setup_waits_for_the_mutex_the_app_holds() {
    let script = script();
    let defined: Vec<&str> = script
        .lines()
        .filter_map(|line| line.strip_prefix("#define RunningMutex "))
        .collect();
    assert_eq!(defined, [format!("\"{RUNNING_MUTEX}\"").as_str()]);
    assert!(script.contains("CheckForMutexes('{#RunningMutex}')"));
}
