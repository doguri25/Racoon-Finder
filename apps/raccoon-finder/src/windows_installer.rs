//! The Windows installer's script (the one `.iss` file in `installer/windows`): before the
//! uninstaller deletes the launcher, it reads the File Explorer replacement's keys, which must be
//! the ones [`rf_ui::winx::changes`] writes; during an update, Setup waits for the mutex the
//! installed app holds, which must be [`RUNNING_MUTEX`], or the one an install under the app's
//! earlier names holds, [`EARLIER_RUNNING_MUTEX`]; and it names the app as
//! [`rf_core::identity`] does, and the earlier install's leftovers it removes as they were named.
//! These tests hold the script to the app.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rf_core::identity::{
    AUMID, DATA_DIR_NAME, DISPLAY_NAME, EARLIER_DISPLAY_NAME, EARLIER_RUNNING_MUTEX, RUNNING_MUTEX,
};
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

/// The value of each `#define <name> ...` of the script.
fn defined<'a>(script: &'a str, name: &str) -> Vec<&'a str> {
    let define = format!("#define {name} ");
    script
        .lines()
        .filter_map(|line| line.strip_prefix(define.as_str()))
        .collect()
}

/// The lines of the script's section `[name]`, without comments and empty lines.
fn section<'a>(script: &'a str, name: &str) -> Vec<&'a str> {
    let head = format!("[{name}]");
    script
        .lines()
        .skip_while(|line| *line != head)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.is_empty() && !line.starts_with(';'))
        .collect()
}

/// The executable of an app named `name`: in lower case, `-` for each space, as the launcher
/// finds it (`apps/rf-open`).
fn exe_of(name: &str) -> String {
    format!("{}.exe", name.to_lowercase().replace(' ', "-"))
}

#[test]
fn setup_waits_for_the_mutex_the_app_holds() {
    let script = script();
    assert_eq!(
        defined(&script, "RunningMutex"),
        [format!("\"{RUNNING_MUTEX}\"").as_str()]
    );
    // An install under the earlier names, which an upgrade replaces, held another.
    assert_eq!(
        defined(&script, "EarlierRunningMutex"),
        [format!("\"{EARLIER_RUNNING_MUTEX}\"").as_str()]
    );
    assert!(script.contains("CheckForMutexes('{#RunningMutex},{#EarlierRunningMutex}')"));
}

/// The script installs the app under the names `rf_core::identity` gives it: the executable of
/// this package, the shortcuts' `AppUserModelID`, the folder, the Apps list's name.
#[test]
fn the_script_names_the_app_as_identity_does() {
    let script = script();
    let exe = format!("{}.exe", env!("CARGO_BIN_NAME"));
    assert_eq!(
        exe,
        exe_of(DISPLAY_NAME),
        "the launcher would not find the app"
    );
    let setting = |name: &str| -> Vec<&str> {
        let key = format!("{name}=");
        script
            .lines()
            .filter_map(|line| line.strip_prefix(key.as_str()))
            .collect()
    };
    for name in [
        "AppName",
        "VersionInfoProductName",
        "UninstallDisplayName",
        "DefaultGroupName",
    ] {
        assert_eq!(setting(name), [DISPLAY_NAME], "{name}");
    }
    assert_eq!(
        setting("AppVerName"),
        [format!("{DISPLAY_NAME} {{#AppVersion}}")]
    );
    assert_eq!(
        setting("DefaultDirName"),
        [format!(r"{{localappdata}}\Programs\{DATA_DIR_NAME}")]
    );
    assert_eq!(
        setting("OutputBaseFilename"),
        [format!(
            "{DATA_DIR_NAME}-setup-{{#AppVersion}}-windows-{{#Arch}}"
        )]
    );
    assert_eq!(setting("UninstallDisplayIcon"), [format!(r"{{app}}\{exe}")]);
    let source = format!(r#"Source: "{{#Source}}\{exe}"; DestDir: "{{app}}""#);
    assert!(script.contains(&source), "[Files] does not install {exe}");
    let icons = section(&script, "Icons");
    assert_eq!(icons.len(), 2, "{icons:?}");
    for icon in icons {
        assert!(
            icon.contains(&format!(
                r#"Filename: "{{app}}\{exe}"; AppUserModelID: "{AUMID}""#
            )),
            "{icon}"
        );
        assert!(
            icon.starts_with(&format!(r#"Name: "{{autoprograms}}\{DISPLAY_NAME}";"#))
                || icon.starts_with(&format!(r#"Name: "{{autodesktop}}\{DISPLAY_NAME}";"#)),
            "{icon}"
        );
    }
}

/// An upgrade of an install under the earlier names removes its program and shortcuts, which
/// this install does not replace; the earlier names appear nowhere else in the script.
#[test]
fn the_install_removes_what_an_earlier_install_left() {
    let script = script();
    let removed = [
        format!(
            r#"Type: files; Name: "{{app}}\{}""#,
            exe_of(EARLIER_DISPLAY_NAME)
        ),
        format!(r#"Type: files; Name: "{{autoprograms}}\{EARLIER_DISPLAY_NAME}.lnk""#),
        format!(r#"Type: files; Name: "{{autodesktop}}\{EARLIER_DISPLAY_NAME}.lnk""#),
    ];
    assert_eq!(section(&script, "InstallDelete"), removed);
    let earlier = EARLIER_DISPLAY_NAME
        .split(' ')
        .next()
        .expect("a name")
        .to_lowercase();
    let named: Vec<&str> = script
        .lines()
        .filter(|line| line.to_lowercase().contains(&earlier))
        .collect();
    let define = format!("#define EarlierRunningMutex \"{EARLIER_RUNNING_MUTEX}\"");
    let expected: Vec<&str> = std::iter::once(define.as_str())
        .chain(removed.iter().map(String::as_str))
        .collect();
    assert_eq!(named, expected);
}
