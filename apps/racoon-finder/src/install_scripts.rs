//! The Linux install scripts (`installer/linux`): `install.sh` and `uninstall.sh` spell the
//! app's identity and its folders themselves, as shell variables, and `app.desktop` is the
//! template of the menu entry. These tests hold them to [`rf_core::identity`], to this
//! executable's name and to the folders [`AppPaths`] gives a Linux install: above all, the
//! program folder lies outside the data folder, which the clean removal deletes whole.
//! The menu entry names the windows' app id, which `rf_ui::run` sets.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rf_core::identity::{BUNDLE_ID, DATA_DIR_NAME, DISPLAY_NAME, INSTALLED_MARKER};
use rf_core::{AppPaths, BaseDirs, Os};
use rf_ui::instance::LOCK_FILE;

const INSTALL: &str = include_str!("../../../installer/linux/install.sh");
const UNINSTALL: &str = include_str!("../../../installer/linux/uninstall.sh");
const DESKTOP: &str = include_str!("../../../installer/linux/app.desktop");
/// Where the app gives its windows their app id (`slint::set_xdg_app_id`).
const UI_RUN: &str = include_str!("../../../crates/rf-ui/src/lib.rs");

/// The name of the executable the scripts install: this one's.
const EXE_NAME: &str = env!("CARGO_BIN_NAME");

/// The variables both scripts set first, and the values they must have.
fn identity() -> [(&'static str, &'static str); 4] {
    [
        ("DATA_DIR_NAME", DATA_DIR_NAME),
        ("BUNDLE_ID", BUNDLE_ID),
        ("DISPLAY_NAME", DISPLAY_NAME),
        ("EXE_NAME", EXE_NAME),
    ]
}

fn scripts() -> [(&'static str, &'static str); 2] {
    [("install.sh", INSTALL), ("uninstall.sh", UNINSTALL)]
}

/// The script's assignments at the top level (`name=value` at the start of a line), in order,
/// with a value in single quotes taken out of them.
fn assignments(script: &str) -> Vec<(&str, &str)> {
    script
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once('=')?;
            let mut chars = name.chars();
            let first = chars.next()?;
            let is_name = (first.is_ascii_alphabetic() || first == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            is_name.then(|| {
                let value = value
                    .strip_prefix('\'')
                    .and_then(|v| v.strip_suffix('\''))
                    .unwrap_or(value);
                (name, value)
            })
        })
        .collect()
}

/// `value` with each `$name` and `${name}` replaced from `vars`; `None` when it holds anything
/// else a shell would expand (an unknown name, `${x:-y}`, `$(…)`, quotes).
fn expand(value: &str, vars: &HashMap<&str, String>) -> Option<String> {
    if value.contains(['"', '\'', '`', ' ']) {
        return None;
    }
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, next) = if let Some(braced) = after.strip_prefix('{') {
            let end = braced.find('}')?;
            (&braced[..end], &braced[end + 1..])
        } else {
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        out.push_str(vars.get(name)?);
        rest = next;
    }
    out.push_str(rest);
    Some(out)
}

/// The lines of `script` from the first one that starts with `first` to the first one after it
/// that starts with `last`, both kept.
fn block<'a>(script: &'a str, first: &str, last: &str) -> Vec<&'a str> {
    let lines: Vec<&str> = script.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with(first))
        .unwrap_or_else(|| panic!("no line starts with {first}"));
    let end = lines[start..]
        .iter()
        .position(|line| line.starts_with(last))
        .unwrap_or_else(|| panic!("no line starts with {last} after {first}"));
    lines[start..=start + end].to_vec()
}

/// The script's top-level variables whose values `expand` can work out, with `HOME` = `home`.
/// A variable set again in a way it can't work out is left out.
fn layout<'a>(script: &'a str, home: &Path) -> HashMap<&'a str, String> {
    let mut vars = HashMap::from([("HOME", home.to_string_lossy().into_owned())]);
    for (name, value) in assignments(script) {
        match expand(value, &vars) {
            Some(value) => vars.insert(name, value),
            None => vars.remove(name),
        };
    }
    vars
}

/// The product's name in lower case, as `crates/rf-core/tests/identity.rs` looks for it.
fn product() -> String {
    DISPLAY_NAME
        .split(' ')
        .next()
        .expect("a name")
        .to_lowercase()
}

#[test]
fn the_scripts_set_the_apps_identity_at_the_top_and_nowhere_else() {
    let product = product();
    for (file, script) in scripts() {
        let set = assignments(script);
        let first: Vec<&str> = set.iter().take(4).map(|&(name, _)| name).collect();
        for (name, expected) in identity() {
            assert!(
                first.contains(&name),
                "{file}: {name} is not among the first variables, {first:?}"
            );
            let values: Vec<&str> = set
                .iter()
                .filter(|&&(n, _)| n == name)
                .map(|&(_, v)| v)
                .collect();
            assert_eq!(values, [expected], "{file}: {name}");
        }
        // A rename of the app changes those lines alone: any other line that is not a comment
        // takes the name from the variables.
        let named: Vec<&str> = script
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .filter(|line| identity().iter().all(|(name, _)| !line.starts_with(name)))
            .filter(|line| line.to_lowercase().contains(&product))
            .collect();
        assert!(named.is_empty(), "{file} spells the app's name: {named:?}");
    }
}

#[test]
fn the_program_folder_is_not_in_the_data_folder_the_clean_removal_deletes() {
    let home = std::env::temp_dir().join("home");
    let exe = home
        .join(".local")
        .join("lib")
        .join(DATA_DIR_NAME)
        .join(EXE_NAME);
    let base = BaseDirs {
        home: Some(home.clone()),
        temp: std::env::temp_dir(),
        ..BaseDirs::default()
    };
    // The folders the app uses on Linux, run from where install.sh puts it.
    let paths = AppPaths::resolve(Os::Other, &exe, &base).expect("the layout");
    let path = |vars: &HashMap<&str, String>, name: &str| {
        PathBuf::from(
            vars.get(name)
                .unwrap_or_else(|| panic!("{name} is not set from plain values")),
        )
    };
    // Both work out every place with the same lines, the menu entry and the icon too (from
    // XDG_DATA_HOME, or from what the first install recorded).
    assert_eq!(
        block(INSTALL, "prog_dir=", "hicolor_dir="),
        block(UNINSTALL, "prog_dir=", "hicolor_dir="),
        "install.sh and uninstall.sh work out the places differently"
    );
    let install = layout(INSTALL, &home);
    let uninstall = layout(UNINSTALL, &home);
    for name in [
        "prog_dir",
        "bin_dir",
        "link",
        "exe",
        "data_root",
        "lock",
        "paths",
    ] {
        assert_eq!(
            path(&install, name),
            path(&uninstall, name),
            "the scripts differ on {name}"
        );
    }
    let program = path(&install, "prog_dir");
    assert_eq!(path(&install, "exe"), exe);
    assert_eq!(program, exe.parent().expect("a folder"));
    assert_eq!(path(&install, "paths").parent(), Some(program.as_path()));
    assert_eq!(
        path(&install, "link"),
        home.join(".local").join("bin").join(EXE_NAME)
    );
    // The data folder is the one the app owns, and the lock is the app's instance lock.
    assert_eq!(paths.owned_paths(), [path(&install, "data_root")]);
    assert_eq!(
        path(&install, "lock"),
        paths.data_dir().join(LOCK_FILE),
        "the lock install.sh tries"
    );
    for owned in paths.owned_paths() {
        assert!(
            !program.starts_with(owned) && !owned.starts_with(&program),
            "the program folder {program:?} and the owned folder {owned:?} overlap"
        );
    }
}

#[test]
fn the_desktop_entry_template_lists_the_app_for_folders_and_install_sh_fills_it_in() {
    let lines: Vec<&str> = DESKTOP
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
    assert_eq!(lines.first(), Some(&"[Desktop Entry]"));
    for line in [
        "Type=Application",
        "Name=@NAME@",
        "Name[ko]=@NAME@",
        "Exec=@EXEC@ %F",
        "Icon=@ICON@",
        "StartupWMClass=@APP_ID@",
        "Terminal=false",
        "Categories=System;FileTools;FileManager;",
        "MimeType=inode/directory;",
    ] {
        assert!(lines.contains(&line), "app.desktop has no line {line}");
    }
    // Each placeholder is one install.sh fills in, and the template spells no identity itself.
    let mut placeholders = BTreeSet::new();
    for line in &lines {
        let mut rest = *line;
        while let Some(start) = rest.find('@') {
            let after = &rest[start + 1..];
            let end = after.find('@').expect("a placeholder ends with @");
            placeholders.insert(&after[..end]);
            rest = &after[end + 1..];
        }
    }
    assert_eq!(
        placeholders,
        BTreeSet::from(["APP_ID", "EXEC", "ICON", "NAME"])
    );
    for name in placeholders {
        assert!(
            INSTALL.contains(&format!("s|@{name}@|")),
            "install.sh does not fill in @{name}@"
        );
        // ...and its check of the template, before anything is installed, knows it.
        assert!(
            INSTALL.contains(&format!("s/@{name}@//g")),
            "install.sh's template check does not know @{name}@"
        );
    }
    // The icon's name and the windows' class are the bundle id, which the app gives its windows
    // as their app id: a dock then shows them with the entry's icon.
    for name in ["ICON", "APP_ID"] {
        assert!(
            INSTALL.contains(&format!("s|@{name}@|$(sed_text \"$BUNDLE_ID\")|g")),
            "install.sh does not fill in @{name}@ with BUNDLE_ID"
        );
    }
    let code: String = UI_RUN
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//"))
        .collect();
    assert!(
        code.contains("set_xdg_app_id(rf_core::identity::BUNDLE_ID)"),
        "rf_ui::run gives the windows no app id, or not BUNDLE_ID"
    );
    let product = product();
    for line in &lines {
        assert!(
            !line.to_lowercase().contains(&product),
            "app.desktop spells the app's name: {line}"
        );
    }
}

/// The update installs a copy over itself only when the marker is beside its executable
/// (`rf_ui::update::detect`): install.sh puts it there, under the name the app looks for, once
/// the program is whole, and uninstall.sh removes the program folder only with it.
#[test]
fn install_sh_leaves_the_marker_the_update_knows_an_installed_copy_by() {
    let marker = format!("\"$prog_dir/{INSTALLED_MARKER}\"");
    let made = format!(": >{marker}");
    assert!(INSTALL.contains(&made), "install.sh does not make {marker}");
    let made_at = INSTALL.find(&made).expect("made");
    let program_at = INSTALL
        .find("put \"$here/$EXE_NAME\" \"$exe\" 755")
        .expect("install.sh copies the program");
    assert!(
        program_at < made_at,
        "install.sh makes the marker before it copies the program"
    );
    assert!(
        UNINSTALL.contains(&format!("[ -f {marker} ]")),
        "uninstall.sh does not look for {marker}"
    );
}
