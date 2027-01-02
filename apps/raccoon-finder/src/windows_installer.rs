//! The Windows installer's script (the one `.iss` file in `installer/windows`): before the
//! uninstaller deletes the launcher, it reads the File Explorer replacement's keys, which must be
//! the ones [`rf_ui::winx::changes`] writes; during an update, Setup waits for the mutex the
//! installed app holds, which must be [`RUNNING_MUTEX`], or the one an install under the app's
//! earlier names holds, [`EARLIER_RUNNING_MUTEX`]; it has a running app end, and turns its tasks on,
//! by the app's own options ([`crate::quit`], [`crate::winx`], [`crate::resident`]), and says each
//! of their failures; and it names the app as
//! [`rf_core::identity`] does, and the earlier install's leftovers it removes as they were named,
//! its desktop shortcut made again under the app's name.
//! These tests hold the script to the app.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rf_core::identity::{
    AUMID, DATA_DIR_NAME, DISPLAY_NAME, EARLIER_DISPLAY_NAME, EARLIER_RUNNING_MUTEX, RUNNING_MUTEX,
    SECRET_PREFIX,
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

/// The line `[Code]` looks for the desktop shortcut of an install under the earlier names with.
fn earlier_desktop_icon_looked_for() -> String {
    format!(
        r"  EarlierDesktopIcon := FileExists(ExpandConstant('{{autodesktop}}\{EARLIER_DISPLAY_NAME}.lnk'));"
    )
}

/// The text of the `[Code]` routine that starts with the line `head`, to its first `end;`.
fn routine<'a>(script: &'a str, head: &str) -> &'a str {
    let start = script
        .find(&format!("\n{head}\n"))
        .unwrap_or_else(|| panic!("no {head}"));
    let rest = &script[start + 1..];
    &rest[..rest.find("\nend;\n").expect("the routine ends")]
}

/// An upgrade of an install under the earlier names removes its program and shortcuts, which
/// this install does not replace; the earlier names appear nowhere else in the script but where
/// `[Code]` looks for the desktop shortcut before it is removed.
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
    let looked_for = earlier_desktop_icon_looked_for();
    let expected: Vec<&str> = std::iter::once(define.as_str())
        .chain(removed.iter().map(String::as_str))
        .chain(std::iter::once(looked_for.as_str()))
        .collect();
    assert_eq!(named, expected);
}

/// The desktop shortcut of an install under the earlier names, which `[InstallDelete]` removes,
/// is made again under the app's name. With `UsePreviousTasks=no` and its task unticked at first
/// it would be gone, an update's silent run included. So `[Code]` looks for it before anything is
/// removed, ticks the task's box once its page is shown (the list of tasks is empty before, so
/// `WizardSelectTasks` in `InitializeWizard` would tick nothing), and the shortcut's `Check`
/// makes it in a silent run whatever the tasks are.
#[test]
fn an_upgrade_keeps_the_desktop_shortcut_an_earlier_install_had() {
    let script = script();
    assert!(
        section(&script, "Setup").contains(&"UsePreviousTasks=no"),
        "the tasks start as [Tasks] says"
    );
    assert!(
        section(&script, "Tasks").contains(
            &r#"Name: "desktopicon"; Description: "{cm:RfDesktopIcon}"; Flags: unchecked"#
        )
    );
    let desktop: Vec<&str> = section(&script, "Icons")
        .into_iter()
        .filter(|icon| icon.starts_with(r#"Name: "{autodesktop}\"#))
        .collect();
    assert_eq!(desktop.len(), 1, "{desktop:?}");
    assert!(
        desktop[0].ends_with("; Check: DesktopIconWanted") && !desktop[0].contains("Tasks:"),
        "{}",
        desktop[0]
    );
    assert!(
        routine(&script, "procedure InitializeWizard();")
            .contains(&format!("\n{}\n", earlier_desktop_icon_looked_for()))
    );
    let page = routine(&script, "procedure CurPageChanged(CurPageID: Integer);");
    assert!(
        page.contains(
            "if (CurPageID = wpSelectTasks) and EarlierDesktopIcon and not DesktopIconOffered then"
        ) && page.contains("DesktopIconOffered := True;")
            && page.contains("WizardSelectTasks('desktopicon');"),
        "{page}"
    );
    assert!(
        routine(&script, "function DesktopIconWanted(): Boolean;").contains(
            "Result := WizardIsTaskSelected('desktopicon') or (WizardSilent and EarlierDesktopIcon);"
        )
    );
}

/// An upgrade takes the folder of the install before it only while that folder is there: the
/// record Setup reads it from is the one of this script's `AppId`, and a folder deleted by hand
/// (the record left in the Apps list) is not made again under its old name.
#[test]
fn a_previous_folder_that_is_gone_is_not_used_again() {
    let script = script();
    let setting = |name: &str| -> Vec<&str> {
        let key = format!("{name}=");
        script
            .lines()
            .filter_map(|line| line.strip_prefix(key.as_str()))
            .collect()
    };
    // `{{` is Inno's escape for a brace: the AppId is the GUID in braces, its record that with
    // `_is1`.
    let app_id = setting("AppId");
    assert_eq!(app_id.len(), 1, "{app_id:?}");
    let guid = app_id[0]
        .strip_prefix('{')
        .expect("the AppId's brace is escaped");
    assert_eq!(
        defined(&script, "UninstallKey"),
        [format!("\"{guid}_is1\"").as_str()]
    );
    assert_eq!(setting("UsePreviousAppDir"), ["PreviousAppDirThere"]);
    assert_eq!(
        setting("DefaultDirName"),
        [format!(r"{{localappdata}}\Programs\{DATA_DIR_NAME}").as_str()]
    );
    let there = routine(&script, "function PreviousAppDirThere(): Boolean;");
    assert!(
        there.contains("Result := True;")
            && there.contains(
                r"RegQueryStringValue(HKA, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#UninstallKey}',"
            )
            && there.contains("'Inno Setup: App Path', Dir) and (Dir <> '') and not DirExists(Dir) then")
            && there.contains("Result := False;"),
        "{there}"
    );
}

/// Every message the script says is there in English and in Korean, those of a task's failures
/// too, whose names `[Code]` puts together from the task's prefix; its other names stand whole in
/// quotes.
#[test]
fn every_message_is_there_in_both_languages() {
    let script = script();
    let messages = section(&script, "CustomMessages");
    let prefixes = ["RfWinx", "RfResident"];
    let mut used: BTreeSet<String> = script
        .split("'Rf")
        .skip(1)
        .map(|rest| format!("Rf{}", &rest[..rest.find('\'').expect("the quote ends")]))
        .filter(|name| !prefixes.contains(&name.as_str()))
        .collect();
    used.extend(
        script
            .split("{cm:")
            .skip(1)
            .map(|rest| rest[..rest.find('}').expect("the constant ends")].to_owned()),
    );
    for prefix in prefixes {
        for failure in ["NotStarted", "NotHere", "Running", "Failed"] {
            assert!(script.contains(&format!("CustomMessage(Prefix + '{failure}')")));
            used.insert(format!("{prefix}{failure}"));
        }
    }
    for name in &used {
        for language in ["english", "korean"] {
            let line = format!("{language}.{name}=");
            assert_eq!(
                messages
                    .iter()
                    .filter(|said| said.starts_with(&line))
                    .count(),
                1,
                "{line}"
            );
        }
    }
    assert_eq!(messages.len(), 2 * used.len(), "a message nothing says");
}

/// What `[CustomMessages]` has under `name`, in each language.
fn said<'a>(script: &'a str, name: &str) -> [&'a str; 2] {
    let messages = section(script, "CustomMessages");
    ["english", "korean"].map(|language| {
        let line = format!("{language}.{name}=");
        let mut said = messages.iter().filter_map(|said| said.strip_prefix(&line));
        said.next().unwrap_or_else(|| panic!("no {line}"))
    })
}

/// `--cleanup` forgets the saved keys before it does what can fail, and runs without a window. So the
/// uninstaller says where they can be left when it did not all work, or did not run, and that they can be
/// gone when it stops after that: only before that is it true that nothing was removed.
#[test]
fn the_uninstaller_tells_of_the_saved_keys() {
    let script = script();
    for name in ["RfCleanupPartly", "RfCleanupNotStarted"] {
        for said in said(&script, name) {
            assert!(said.contains(SECRET_PREFIX), "{name}: {said}");
        }
    }
    let nothing = ["nothing was removed", "아무것도 지우지 않았습니다"];
    for said in said(&script, "RfWinxStillOn") {
        assert!(said.contains("AI"), "{said}");
        assert!(!nothing.iter().any(|text| said.contains(text)), "{said}");
    }
    // The log has one line for every such stop.
    assert!(script.contains("Log('stopping the uninstall, no file removed: '"));
    for name in ["RfCleanupRunning", "RfBackupFailed"] {
        let said = said(&script, name);
        assert!(said[0].contains(nothing[0]) && said[1].contains(nothing[1]));
    }
}

/// The tasks winx and resident are off unless the run asks for them, and the app itself turns
/// them on once its files are in place.
#[test]
fn the_app_turns_the_tasks_on() {
    let script = script();
    let tasks = section(&script, "Tasks");
    let code = routine(&script, "procedure CurStepChanged(CurStep: TSetupStep);");
    assert!(code.contains("if CurStep <> ssPostInstall then Exit;"));
    for (task, option, prefix) in [
        ("winx", crate::winx::OPTION, "RfWinx"),
        ("resident", crate::resident::OPTION, "RfResident"),
    ] {
        let line = format!(r#"Name: "{task}"; Description: "{{cm:{prefix}}}"; Flags: unchecked"#);
        assert!(tasks.contains(&line.as_str()), "{line}");
        let on = format!(
            "  if WizardIsTaskSelected('{task}') then\n    TurnOn('{option} on', '{prefix}');"
        );
        assert!(code.contains(&on), "{on}");
    }
    let turn_on = routine(&script, "procedure TurnOn(const Params, Prefix: String);");
    assert!(turn_on.contains("Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code)"));
}

/// Before anything is installed, an installed copy that runs is asked to end, by the app's own
/// option; one that still runs stops the install.
#[test]
fn setup_ends_a_running_app_first() {
    let script = script();
    let prepare = routine(
        &script,
        "function PrepareToInstall(var NeedsRestart: Boolean): String;",
    );
    assert!(prepare.contains("Result := EndRunningApp();"), "{prepare}");
    let end = routine(&script, "function EndRunningApp(): String;");
    let exec = format!(
        "Exec(Exe, '{}', '', SW_HIDE, ewWaitUntilTerminated, Code)",
        crate::quit::OPTION
    );
    let still_running = format!(
        "else if Code = {} then",
        crate::cleanup::Exit::StillRunning.code()
    );
    for part in [
        "if not CheckForMutexes('{#RunningMutex}') or not FileExists(Exe) then Exit;",
        exec.as_str(),
        still_running.as_str(),
        "Result := CustomMessage('RfQuitRunning');",
    ] {
        assert!(end.contains(part), "{part} in {end}");
    }
}
