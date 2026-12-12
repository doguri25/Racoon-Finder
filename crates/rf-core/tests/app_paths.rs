use std::path::{Path, PathBuf};

use rf_core::app_paths::{INSTANCE_LOCK_FILE, instance_lock_held};
use rf_core::identity::{BUNDLE_ID, DATA_DIR_NAME, EARLIER_BUNDLE_ID, EARLIER_DATA_DIR_NAME};
use rf_core::{AppPaths, BaseDirs, EarlierMove, EarlierPlace, Error, InstallMode, Os, PathError};

struct Fake {
    _dir: tempfile::TempDir,
    root: PathBuf,
    exe: PathBuf,
    base: BaseDirs,
}

fn fake() -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    std::fs::create_dir(root.join("bin")).unwrap();
    let base = BaseDirs {
        home: Some(root.join("home")),
        app_data: Some(root.join("Roaming")),
        local_app_data: Some(root.join("Local")),
        temp: root.join("Temp"),
    };
    Fake {
        exe: root.join("bin").join("app.exe"),
        _dir: dir,
        root,
        base,
    }
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn windows_installed_layout() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    let roaming = f.root.join("Roaming").join(DATA_DIR_NAME);
    let local = f.root.join("Local").join(DATA_DIR_NAME);
    assert_eq!(p.mode(), InstallMode::Installed);
    assert_eq!(p.config_dir(), roaming);
    assert_eq!(p.data_dir(), local.join("state"));
    assert_eq!(p.cache_dir(), local.join("cache"));
    assert_eq!(p.log_dir(), local.join("logs"));
    assert_eq!(p.temp_dir(), f.root.join("Temp"));
    assert_eq!(p.preferences_file(), None);
    assert_eq!(p.owned_paths(), [roaming, local]);
    assert_eq!(p.installed_program_dir(), None);
}

#[test]
fn macos_layout() {
    let f = fake();
    let p = AppPaths::resolve(Os::MacOs, &f.exe, &f.base).unwrap();
    let lib = f.root.join("home").join("Library");
    let support = lib.join("Application Support").join(BUNDLE_ID);
    let caches = lib.join("Caches").join(BUNDLE_ID);
    let logs = lib.join("Logs").join(BUNDLE_ID);
    let plist = lib.join("Preferences").join(format!("{BUNDLE_ID}.plist"));
    assert_eq!(p.mode(), InstallMode::Installed);
    assert_eq!(p.config_dir(), support);
    assert_eq!(p.data_dir(), support.join("state"));
    assert_eq!(p.cache_dir(), caches);
    assert_eq!(p.log_dir(), logs);
    assert_eq!(p.preferences_file(), Some(plist.as_path()));
    assert_eq!(p.owned_paths(), [support, caches, logs, plist]);
    assert_eq!(p.installed_program_dir(), None);
}

#[test]
fn portable_marker_puts_everything_under_data() {
    let f = fake();
    std::fs::write(f.root.join("bin").join("portable"), b"").unwrap();
    let only_temp = BaseDirs {
        temp: f.base.temp.clone(),
        ..BaseDirs::default()
    };
    let p = AppPaths::resolve(Os::Windows, &f.exe, &only_temp).unwrap();
    let data = f.root.join("bin").join("data");
    assert_eq!(p.mode(), InstallMode::Portable);
    assert_eq!(p.config_dir(), data.join("config"));
    assert_eq!(p.data_dir(), data.join("state"));
    assert_eq!(p.cache_dir(), data.join("cache"));
    assert_eq!(p.log_dir(), data.join("logs"));
    assert_eq!(p.temp_dir(), data.join("tmp"));
    assert_eq!(p.owned_paths(), [data]);
    assert_eq!(p.installed_program_dir(), None);
    // A portable copy on Linux too: nothing installed it.
    let p = AppPaths::resolve(Os::Other, &f.exe, &only_temp).unwrap();
    assert_eq!(p.installed_program_dir(), None);
}

#[test]
fn portable_needs_a_file_and_is_ignored_on_macos() {
    let f = fake();
    std::fs::create_dir(f.root.join("bin").join("portable")).unwrap();
    assert_eq!(
        AppPaths::resolve(Os::Windows, &f.exe, &f.base)
            .unwrap()
            .mode(),
        InstallMode::Installed
    );
    let g = fake();
    std::fs::write(g.root.join("bin").join("portable"), b"").unwrap();
    assert_eq!(
        AppPaths::resolve(Os::MacOs, &g.exe, &g.base)
            .unwrap()
            .mode(),
        InstallMode::Installed
    );
}

#[test]
fn ensure_dirs_creates_only_the_layout() {
    let f = fake();
    std::fs::write(f.root.join("bin").join("portable"), b"").unwrap();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    p.ensure_dirs().unwrap();
    for d in [
        p.config_dir(),
        p.data_dir(),
        p.cache_dir(),
        p.log_dir(),
        p.temp_dir(),
    ] {
        assert!(d.is_dir(), "{}", d.display());
    }
    assert_eq!(names(&f.root.join("bin")), ["data", "portable"]);
    assert_eq!(names(&f.root), ["bin"]);
}

#[test]
fn missing_or_relative_inputs_are_errors() {
    let f = fake();
    let no_appdata = BaseDirs {
        app_data: None,
        ..f.base.clone()
    };
    assert!(matches!(
        AppPaths::resolve(Os::Windows, &f.exe, &no_appdata),
        Err(Error::MissingEnv("APPDATA"))
    ));
    let no_local = BaseDirs {
        local_app_data: None,
        ..f.base.clone()
    };
    assert!(matches!(
        AppPaths::resolve(Os::Windows, &f.exe, &no_local),
        Err(Error::MissingEnv("LOCALAPPDATA"))
    ));
    let no_home = BaseDirs {
        home: None,
        ..f.base.clone()
    };
    assert!(matches!(
        AppPaths::resolve(Os::MacOs, &f.exe, &no_home),
        Err(Error::MissingEnv("HOME"))
    ));
    let rel = BaseDirs {
        app_data: Some(PathBuf::from("Roaming")),
        ..f.base.clone()
    };
    assert!(matches!(
        AppPaths::resolve(Os::Windows, &f.exe, &rel),
        Err(Error::Path(PathError::NotAbsolute(_)))
    ));
    assert!(matches!(
        AppPaths::resolve(Os::Windows, Path::new("app.exe"), &f.base),
        Err(Error::Path(PathError::NotAbsolute(_)))
    ));
}

#[test]
fn other_os_uses_home_local_share() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let root = f
        .root
        .join("home")
        .join(".local")
        .join("share")
        .join(DATA_DIR_NAME);
    assert_eq!(p.config_dir(), root.join("config"));
    assert_eq!(p.owned_paths(), [root]);
    // Where install.sh puts the program.
    let program = f
        .root
        .join("home")
        .join(".local")
        .join("lib")
        .join(DATA_DIR_NAME);
    assert_eq!(p.installed_program_dir(), Some(program.as_path()));
}

#[test]
fn from_env_reads_temp_dir() {
    assert_eq!(BaseDirs::from_env().temp, std::env::temp_dir());
}

// --- An install under the earlier names (PRD Q1) -----------------------------------------------

fn place(earlier: PathBuf, current: PathBuf) -> EarlierPlace {
    EarlierPlace { earlier, current }
}

#[test]
fn windows_earlier_places_are_the_two_folders_under_the_earlier_name() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    let (roaming, local) = (f.root.join("Roaming"), f.root.join("Local"));
    assert_eq!(
        p.earlier_places(),
        [
            place(
                roaming.join(EARLIER_DATA_DIR_NAME),
                roaming.join(DATA_DIR_NAME)
            ),
            place(local.join(EARLIER_DATA_DIR_NAME), local.join(DATA_DIR_NAME)),
        ]
    );
}

#[test]
fn macos_earlier_places_are_named_with_the_earlier_bundle_id() {
    let f = fake();
    let p = AppPaths::resolve(Os::MacOs, &f.exe, &f.base).unwrap();
    let lib = f.root.join("home").join("Library");
    let pair = |folder: &str| {
        place(
            lib.join(folder).join(EARLIER_BUNDLE_ID),
            lib.join(folder).join(BUNDLE_ID),
        )
    };
    let prefs = lib.join("Preferences");
    assert_eq!(
        p.earlier_places(),
        [
            pair("Application Support"),
            pair("Caches"),
            pair("Logs"),
            place(
                prefs.join(format!("{EARLIER_BUNDLE_ID}.plist")),
                prefs.join(format!("{BUNDLE_ID}.plist"))
            ),
        ]
    );
}

#[test]
fn other_earlier_place_is_the_share_folder_under_the_earlier_name() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let share = f.root.join("home").join(".local").join("share");
    assert_eq!(
        p.earlier_places(),
        [place(
            share.join(EARLIER_DATA_DIR_NAME),
            share.join(DATA_DIR_NAME)
        )]
    );
}

/// Each earlier place goes to one of the folders the app owns, in their order: what the clean
/// removal deletes is what the move fills.
#[test]
fn the_earlier_places_go_to_the_owned_paths() {
    let f = fake();
    for os in [Os::Windows, Os::MacOs, Os::Other] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        let current: Vec<&Path> = p
            .earlier_places()
            .iter()
            .map(|e| e.current.as_path())
            .collect();
        let owned: Vec<&Path> = p.owned_paths().iter().map(PathBuf::as_path).collect();
        assert_eq!(current, owned, "{os:?}");
        for e in p.earlier_places() {
            assert_ne!(e.earlier, e.current, "{os:?}");
            assert_eq!(e.earlier.parent(), e.current.parent(), "{os:?}");
        }
    }
}

#[test]
fn a_portable_copy_has_no_earlier_places_and_moves_nothing() {
    let f = fake();
    std::fs::write(f.root.join("bin").join("portable"), b"").unwrap();
    // An earlier install's folder on the same machine is not the portable copy's.
    let share = f.root.join("home").join(".local").join("share");
    std::fs::create_dir_all(share.join(EARLIER_DATA_DIR_NAME)).unwrap();
    for os in [Os::Windows, Os::Other] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        assert_eq!(p.mode(), InstallMode::Portable);
        assert_eq!(p.earlier_places(), []);
        assert!(p.move_earlier_data().is_empty());
    }
    assert_eq!(names(&share), [EARLIER_DATA_DIR_NAME]);
    assert_eq!(names(&f.root.join("bin")), ["portable"]);
}

#[test]
fn the_earlier_folders_are_renamed_to_the_current_names() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    for e in p.earlier_places() {
        std::fs::create_dir_all(e.earlier.join("state")).unwrap();
        std::fs::write(e.earlier.join("state").join("ledger.json"), b"kept").unwrap();
    }
    let done = p.move_earlier_data();
    assert_eq!(done.len(), 2);
    for (outcome, e) in done.iter().zip(p.earlier_places()) {
        assert!(
            matches!(outcome, EarlierMove::Moved(moved) if moved == e),
            "{outcome}"
        );
        assert!(!e.earlier.exists());
        let ledger = e.current.join("state").join("ledger.json");
        assert_eq!(std::fs::read(ledger).unwrap(), b"kept");
    }
    assert_eq!(names(&f.root.join("Roaming")), [DATA_DIR_NAME]);
    assert_eq!(names(&f.root.join("Local")), [DATA_DIR_NAME]);
    // Once moved, a second start finds nothing to move.
    assert!(p.move_earlier_data().is_empty());
}

/// macOS keeps a file among them, the preferences, which moves as the folders do; a place with
/// nothing at its earlier path is not reported and nothing is made for it.
#[test]
fn the_earlier_preferences_file_moves_and_missing_places_are_skipped() {
    let f = fake();
    let p = AppPaths::resolve(Os::MacOs, &f.exe, &f.base).unwrap();
    let support = &p.earlier_places()[0];
    let plist = &p.earlier_places()[3];
    std::fs::create_dir_all(&support.earlier).unwrap();
    std::fs::create_dir_all(plist.earlier.parent().unwrap()).unwrap();
    std::fs::write(&plist.earlier, b"<plist/>").unwrap();
    let done = p.move_earlier_data();
    let moved: Vec<&EarlierPlace> = done
        .iter()
        .map(|outcome| match outcome {
            EarlierMove::Moved(place) => place,
            other => panic!("{other}"),
        })
        .collect();
    assert_eq!(moved, [support, plist]);
    assert!(support.current.is_dir());
    assert_eq!(std::fs::read(&plist.current).unwrap(), b"<plist/>");
    let lib = f.root.join("home").join("Library");
    for folder in ["Caches", "Logs"] {
        assert!(!lib.join(folder).exists(), "{folder} was made");
    }
}

#[test]
fn nothing_is_moved_over_what_is_at_the_current_path() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let e = &p.earlier_places()[0];
    std::fs::create_dir_all(&e.earlier).unwrap();
    std::fs::write(e.earlier.join("settings.toml"), b"earlier").unwrap();
    // Not even an empty folder.
    std::fs::create_dir_all(&e.current).unwrap();
    let done = p.move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::CurrentTaken(left)] if left == e),
        "{done:?}"
    );
    assert_eq!(
        std::fs::read(e.earlier.join("settings.toml")).unwrap(),
        b"earlier"
    );
    assert_eq!(names(&e.current), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_link_is_neither_moved_nor_moved_over() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let e = &p.earlier_places()[0];
    let elsewhere = f.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(e.earlier.parent().unwrap()).unwrap();
    // The earlier path is a link: left as it is.
    std::os::unix::fs::symlink(&elsewhere, &e.earlier).unwrap();
    let done = p.move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::Link(left)] if left == e),
        "{done:?}"
    );
    assert!(std::fs::symlink_metadata(&e.earlier).unwrap().is_symlink());
    assert!(std::fs::symlink_metadata(&e.current).is_err());
    // A link at the current path that leads nowhere is something there too.
    std::fs::remove_file(&e.earlier).unwrap();
    std::fs::create_dir(&e.earlier).unwrap();
    std::os::unix::fs::symlink(f.root.join("nowhere"), &e.current).unwrap();
    let done = p.move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::CurrentTaken(left)] if left == e),
        "{done:?}"
    );
    assert!(e.earlier.is_dir());
}

#[test]
fn a_failed_rename_is_reported_and_leaves_the_earlier_path() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    for e in p.earlier_places() {
        std::fs::create_dir_all(&e.earlier).unwrap();
        std::fs::write(e.earlier.join("settings.toml"), b"earlier").unwrap();
    }
    // As Windows refuses while the earlier app has a file in the folder open; the other place
    // still moves.
    let local = &p.earlier_places()[1];
    let done = p.move_earlier_data_with(
        |_| false,
        |from, to| {
            if from == local.earlier {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            } else {
                std::fs::rename(from, to)
            }
        },
    );
    match done.as_slice() {
        [
            EarlierMove::Moved(roaming),
            EarlierMove::Failed(failed, error),
        ] => {
            assert_eq!(roaming, &p.earlier_places()[0]);
            assert_eq!(failed, local);
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        }
        other => panic!("{other:?}"),
    }
    let said = done[1].to_string();
    assert!(said.contains("could not move"), "{said}");
    assert_eq!(
        std::fs::read(local.earlier.join("settings.toml")).unwrap(),
        b"earlier"
    );
    assert!(!local.current.exists());
}

// --- An app that runs on the data (its instance lock held) ---------------------------------------

/// The instance locks are in the data folder of the layout under the earlier names, where 0.7.1
/// and before held it, and in the current one; a portable copy has none.
#[test]
fn the_instance_locks_are_in_the_data_folders_of_both_names() {
    let f = fake();
    let home = f.root.join("home");
    let support = home.join("Library").join("Application Support");
    for (os, earlier) in [
        (
            Os::Windows,
            f.root
                .join("Local")
                .join(EARLIER_DATA_DIR_NAME)
                .join("state"),
        ),
        (Os::MacOs, support.join(EARLIER_BUNDLE_ID).join("state")),
        (
            Os::Other,
            home.join(".local")
                .join("share")
                .join(EARLIER_DATA_DIR_NAME)
                .join("state"),
        ),
    ] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        assert_eq!(
            p.instance_locks(),
            [
                earlier.join(INSTANCE_LOCK_FILE),
                p.data_dir().join(INSTANCE_LOCK_FILE)
            ],
            "{os:?}"
        );
        // The earlier one is the earlier data folder's, wherever the app runs.
        let kept = p.clone().keep_earlier_places_where(|_| true);
        assert_eq!(kept.instance_locks(), p.instance_locks(), "{os:?}");
        assert_eq!(
            kept.data_dir().join(INSTANCE_LOCK_FILE),
            earlier.join(INSTANCE_LOCK_FILE)
        );
    }
    std::fs::write(f.root.join("bin").join("portable"), b"").unwrap();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    assert_eq!(p.instance_locks(), Vec::<PathBuf>::new());
}

/// While an app holds an instance lock, it runs on the data: nothing is moved on this start, and
/// the app runs on the earlier places, so that a second start finds the app that runs.
#[test]
fn nothing_moves_while_an_app_holds_an_instance_lock() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    for e in p.earlier_places() {
        std::fs::create_dir_all(e.earlier.join("state")).unwrap();
        std::fs::write(e.earlier.join("state").join("ledger.json"), b"earlier").unwrap();
    }
    // The earlier app's, or this app's on the current data folder with a place a move left.
    for held in p.instance_locks().to_vec() {
        let mut asked = Vec::new();
        let done = p.move_earlier_data_with(
            |lock| {
                asked.push(lock.to_path_buf());
                lock == held
            },
            |from, _| panic!("moved {}", from.display()),
        );
        let found = p
            .instance_locks()
            .iter()
            .position(|lock| *lock == held)
            .unwrap();
        assert_eq!(
            asked,
            p.instance_locks()[..=found],
            "asked once each, in order"
        );
        assert_eq!(done.len(), 2);
        for (outcome, e) in done.iter().zip(p.earlier_places()) {
            assert!(
                matches!(outcome, EarlierMove::InUse(left, lock) if left == e && *lock == held),
                "{outcome}"
            );
            let said = outcome.to_string();
            assert!(
                said.contains("is held") && said.contains("next start tries again"),
                "{said}"
            );
        }
        for e in p.earlier_places() {
            assert!(e.is_unmoved());
        }
        let paths = p.clone().keep_unmoved_earlier_places();
        assert_eq!(paths.config_dir(), p.earlier_places()[0].earlier);
        assert_eq!(
            paths.data_dir(),
            p.earlier_places()[1].earlier.join("state")
        );
    }
}

/// The locks are looked at only when there is something to move.
#[test]
fn the_locks_are_not_looked_at_with_nothing_to_move() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let never = |lock: &Path| -> bool { panic!("looked at {}", lock.display()) };
    assert!(p.move_earlier_data_with(never, |_, _| Ok(())).is_empty());
    let e = &p.earlier_places()[0];
    std::fs::create_dir_all(&e.earlier).unwrap();
    std::fs::create_dir_all(&e.current).unwrap();
    let done = p.move_earlier_data_with(never, |_, _| Ok(()));
    assert!(
        matches!(done.as_slice(), [EarlierMove::CurrentTaken(_)]),
        "{done:?}"
    );
}

/// On disk, with the lock held as the app holds it: the earlier app runs, so its folder stays;
/// once it has ended, the lock file it leaves has no app behind it and the move goes on.
#[test]
fn the_earlier_app_s_held_lock_keeps_its_folder_until_it_ends() {
    let f = fake();
    let start = || AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let e = start().earlier_places()[0].clone();
    let lock = e.earlier.join("state").join(INSTANCE_LOCK_FILE);
    assert_eq!(start().instance_locks()[0], lock);
    std::fs::create_dir_all(e.earlier.join("config")).unwrap();
    std::fs::write(e.earlier.join("config").join("settings.toml"), b"earlier").unwrap();
    // No lock file: no app.
    assert!(!instance_lock_held(&lock));
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    let app = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock)
        .unwrap();
    app.try_lock().unwrap();
    assert!(instance_lock_held(&lock));

    let done = start().move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::InUse(..)]),
        "{done:?}"
    );
    assert!(e.is_unmoved());
    assert!(
        std::fs::symlink_metadata(&e.current).is_err(),
        "made the current folder"
    );
    let paths = start().keep_unmoved_earlier_places();
    assert_eq!(paths.data_dir(), lock.parent().unwrap());

    // The earlier app ends; its lock file stays.
    drop(app);
    assert!(lock.is_file());
    assert!(!instance_lock_held(&lock));
    let done = start().move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::Moved(..)]),
        "{done:?}"
    );
    assert_eq!(
        std::fs::read(e.current.join("config").join("settings.toml")).unwrap(),
        b"earlier"
    );
    assert_eq!(start().keep_unmoved_earlier_places(), start());
}

/// What cannot be locked has no app behind it: a folder where the lock file would be.
#[test]
fn a_lock_that_cannot_be_taken_is_not_held() {
    let f = fake();
    let lock = f.root.join(INSTANCE_LOCK_FILE);
    std::fs::create_dir(&lock).unwrap();
    assert!(!instance_lock_held(&lock));
    assert!(!instance_lock_held(
        &f.root.join("nowhere").join(INSTANCE_LOCK_FILE)
    ));
    assert!(!f.root.join("nowhere").exists());
}

#[test]
fn with_no_earlier_install_nothing_is_done_or_made() {
    let f = fake();
    for os in [Os::Windows, Os::MacOs, Os::Other] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        assert!(p.move_earlier_data().is_empty(), "{os:?}");
    }
    assert_eq!(names(&f.root), ["bin"]);
}

// --- The earlier places the data has not left (a failed move) -----------------------------------

/// `path` with its start `from` replaced by `to`.
fn under(path: &Path, from: &Path, to: &Path) -> PathBuf {
    to.join(path.strip_prefix(from).unwrap())
}

/// Windows with the roaming folder moved and the local one not: the settings are the current
/// folder's, the state, cache and logs the earlier local folder's, and both are owned.
#[test]
fn windows_runs_on_the_earlier_local_folder_its_move_left() {
    let f = fake();
    let p = AppPaths::resolve(Os::Windows, &f.exe, &f.base).unwrap();
    let (roaming, local) = (p.earlier_places()[0].clone(), p.earlier_places()[1].clone());
    let kept = p.clone().keep_earlier_places_where(|e| *e == local);
    assert_eq!(kept.config_dir(), roaming.current);
    assert_eq!(kept.data_dir(), local.earlier.join("state"));
    assert_eq!(kept.cache_dir(), local.earlier.join("cache"));
    assert_eq!(kept.log_dir(), local.earlier.join("logs"));
    assert_eq!(kept.temp_dir(), p.temp_dir());
    assert_eq!(kept.preferences_file(), None);
    assert_eq!(
        kept.owned_paths(),
        [roaming.current.clone(), local.earlier.clone()]
    );
    // The places stay, for the move of the next start.
    assert_eq!(kept.earlier_places(), p.earlier_places());
    assert_eq!(kept.mode(), InstallMode::Installed);
}

/// macOS with one of its four places left at a time: just the paths in that place change.
#[test]
fn macos_runs_on_the_one_earlier_place_its_move_left() {
    let f = fake();
    let p = AppPaths::resolve(Os::MacOs, &f.exe, &f.base).unwrap();
    for (i, left) in p.earlier_places().iter().enumerate() {
        let kept = p.clone().keep_earlier_places_where(|e| e == left);
        let mut owned = p.owned_paths().to_vec();
        owned[i] = left.earlier.clone();
        assert_eq!(kept.owned_paths(), owned, "{i}");
        let at = |path: &Path| {
            if path.starts_with(&left.current) {
                under(path, &left.current, &left.earlier)
            } else {
                path.to_path_buf()
            }
        };
        assert_eq!(kept.config_dir(), at(p.config_dir()), "{i}");
        assert_eq!(kept.data_dir(), at(p.data_dir()), "{i}");
        assert_eq!(kept.cache_dir(), at(p.cache_dir()), "{i}");
        assert_eq!(kept.log_dir(), at(p.log_dir()), "{i}");
        assert_eq!(
            kept.preferences_file(),
            p.preferences_file().map(at).as_deref(),
            "{i}"
        );
        // Exactly one of the four kinds of path is the earlier place's.
        let changed = [
            kept.config_dir() != p.config_dir(),
            kept.cache_dir() != p.cache_dir(),
            kept.log_dir() != p.log_dir(),
            kept.preferences_file() != p.preferences_file(),
        ];
        assert_eq!(changed.iter().filter(|c| **c).count(), 1, "{i}");
    }
}

#[test]
fn linux_runs_on_the_earlier_share_folder_its_move_left() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let left = p.earlier_places()[0].clone();
    let kept = p.clone().keep_earlier_places_where(|_| true);
    assert_eq!(kept.config_dir(), left.earlier.join("config"));
    assert_eq!(kept.data_dir(), left.earlier.join("state"));
    assert_eq!(kept.cache_dir(), left.earlier.join("cache"));
    assert_eq!(kept.log_dir(), left.earlier.join("logs"));
    assert_eq!(kept.owned_paths(), [left.earlier]);
    // The program is not data: it stays where install.sh puts it.
    assert_eq!(kept.installed_program_dir(), p.installed_program_dir());
    assert_eq!(kept.temp_dir(), p.temp_dir());
}

#[test]
fn with_nothing_left_behind_the_layout_is_the_current_one() {
    let f = fake();
    for os in [Os::Windows, Os::MacOs, Os::Other] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        assert_eq!(p.clone().keep_earlier_places_where(|_| false), p, "{os:?}");
        // On disk nothing is there: nothing is unmoved.
        assert_eq!(p.clone().keep_unmoved_earlier_places(), p, "{os:?}");
    }
}

#[test]
fn a_portable_copy_keeps_its_own_layout() {
    let f = fake();
    std::fs::write(f.root.join("bin").join("portable"), b"").unwrap();
    for os in [Os::Windows, Os::Other] {
        let p = AppPaths::resolve(os, &f.exe, &f.base).unwrap();
        assert_eq!(p.clone().keep_earlier_places_where(|_| true), p, "{os:?}");
    }
}

/// As the app starts, on disk: a move that fails leaves the app on the earlier folder for that
/// run, which it fills; the next start moves it.
#[test]
fn a_failed_move_runs_on_the_earlier_folder_and_the_next_start_moves_it() {
    let f = fake();
    let start = || AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let e = start().earlier_places()[0].clone();
    std::fs::create_dir_all(e.earlier.join("config")).unwrap();
    std::fs::write(e.earlier.join("config").join("settings.toml"), b"earlier").unwrap();
    assert!(e.is_unmoved());

    // The first start: the rename is refused.
    let done = start().move_earlier_data_with(
        |_| false,
        |_, _| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
    );
    assert!(
        matches!(done.as_slice(), [EarlierMove::Failed(..)]),
        "{done:?}"
    );
    let said = done[0].to_string();
    assert!(said.contains("next start tries again"), "{said}");
    let paths = start().keep_unmoved_earlier_places();
    assert_eq!(paths.config_dir(), e.earlier.join("config"));
    assert_eq!(
        std::fs::read(paths.config_dir().join("settings.toml")).unwrap(),
        b"earlier"
    );
    paths.ensure_dirs().unwrap();
    assert!(e.earlier.join("state").is_dir());
    assert!(
        std::fs::symlink_metadata(&e.current).is_err(),
        "made the current folder"
    );
    assert!(e.is_unmoved());

    // The next start: the move goes through, and the app runs on the current folder.
    let done = start().move_earlier_data();
    assert!(
        matches!(done.as_slice(), [EarlierMove::Moved(..)]),
        "{done:?}"
    );
    let paths = start().keep_unmoved_earlier_places();
    assert_eq!(paths, start());
    assert_eq!(
        std::fs::read(paths.config_dir().join("settings.toml")).unwrap(),
        b"earlier"
    );
    assert!(paths.data_dir().is_dir());
    assert!(!e.earlier.exists());
    assert!(!e.is_unmoved());
}

/// A place whose current path is taken, or whose earlier path is a link, is not run on: the
/// app uses the current path, as the move leaves both.
#[test]
fn only_an_unmoved_place_is_run_on() {
    let f = fake();
    let p = AppPaths::resolve(Os::Other, &f.exe, &f.base).unwrap();
    let e = &p.earlier_places()[0];
    std::fs::create_dir_all(&e.earlier).unwrap();
    std::fs::create_dir_all(&e.current).unwrap();
    assert!(!e.is_unmoved());
    assert_eq!(p.clone().keep_unmoved_earlier_places(), p);
    #[cfg(unix)]
    {
        std::fs::remove_dir(&e.current).unwrap();
        std::fs::remove_dir(&e.earlier).unwrap();
        let elsewhere = f.root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &e.earlier).unwrap();
        assert!(!e.is_unmoved());
        assert_eq!(p.clone().keep_unmoved_earlier_places(), p);
    }
}
