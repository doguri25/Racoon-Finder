mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use common::*;
use rf_core::identity::{BUNDLE_ID, EARLIER_TEMP_PREFIX, PORTABLE_MARKER, TEMP_PREFIX};
use rf_ledger::{CleanupAction, EntryId, FakeOp, Ledger, LedgerError, plan_cleanup, run_cleanup};

/// Two applied changes plus files in every owned folder and the OS temp folder.
/// Returns the paths a cleanup must delete, in plan order.
fn used(fx: &Fx) -> Vec<PathBuf> {
    fx.fake.set(&slot(1), s("orig"));
    let mut l = fx.open();
    l.apply("g", set(&slot(1), "a")).unwrap();
    l.apply("g", set(&slot(2), "b")).unwrap();
    for (dir, name) in [
        (fx.paths.config_dir(), "settings.toml"),
        (fx.paths.cache_dir(), "thumb.bin"),
        (fx.paths.log_dir(), "app.log"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), b"x").unwrap();
    }
    let temp = fx.paths.temp_dir();
    std::fs::write(temp.join(format!("{TEMP_PREFIX}1.tmp")), b"x").unwrap();
    std::fs::create_dir_all(temp.join(format!("{TEMP_PREFIX}dir"))).unwrap();
    std::fs::write(temp.join("other.tmp"), b"x").unwrap();
    let mut deletes = fx.paths.owned_paths().to_vec();
    deletes.push(temp.join(format!("{TEMP_PREFIX}1.tmp")));
    deletes.push(temp.join(format!("{TEMP_PREFIX}dir")));
    deletes
}

fn as_deletes(paths: &[PathBuf]) -> Vec<CleanupAction> {
    paths.iter().cloned().map(CleanupAction::Delete).collect()
}

fn cleanup(fx: &Fx) -> rf_ledger::CleanupReport {
    run_cleanup(&fx.paths, Box::new(fx.fake.clone()), |_| Ok(())).unwrap()
}

#[test]
fn dry_run_lists_reverts_then_deletes_and_changes_nothing() {
    let fx = installed();
    let deletes = used(&fx);
    let calls = fx.fake.calls().len();
    let mut want = vec![
        CleanupAction::Revert {
            id: EntryId(2),
            change: r"HKCU\Software\T2 @ v".into(),
        },
        CleanupAction::Revert {
            id: EntryId(1),
            change: r"HKCU\Software\T1 @ v".into(),
        },
    ];
    want.extend(as_deletes(&deletes));
    assert_eq!(plan_cleanup(&fx.paths).unwrap(), want);
    assert_eq!(fx.fake.calls().len(), calls);
    assert!(deletes.iter().all(|p| p.exists()));
    assert_eq!(Ledger::inspect(&fx.paths).unwrap().len(), 2);
}

/// What the app left in the system before its data folder was deleted goes with the cleanup too,
/// when the app can tell that it is its own.
#[test]
fn what_the_ledger_has_lost_goes_with_the_cleanup() {
    let fx = installed();
    for (n, value) in [(1, "mine"), (2, "theirs"), (3, "mine")] {
        fx.fake.set(&slot(n), s(value));
    }
    let mut l = fx.open();
    assert_eq!(l.value_of(&slot(1)).unwrap(), s("mine"));
    // It has what was before it, so it stays the entry of its slot.
    l.apply("g", set(&slot(3), "new")).unwrap();
    drop(l);
    let mut adopted = Vec::new();
    let report = run_cleanup(&fx.paths, Box::new(fx.fake.clone()), |ledger| {
        for n in 1..=3 {
            adopted.push(ledger.adopt("g", set(&slot(n), "mine"), Vec::new())?);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(adopted, [true, false, false]);
    assert!(report.is_complete());
    let left = [1, 2, 3].map(|n| fx.fake.get(&slot(n)));
    assert_eq!(left, [None, s("theirs"), s("mine")]);
}

#[test]
fn a_portable_copy_adopts_nothing_and_asks_the_system_nothing() {
    let fx = portable();
    fx.fake.set(&slot(1), s("mine"));
    let mut l = fx.open();
    assert!(!l.adopt("g", set(&slot(1), "mine"), Vec::new()).unwrap());
    assert_eq!(l.value_of(&slot(1)).unwrap(), None);
    assert_eq!(l.entries(), []);
    assert_eq!(fx.fake.calls(), []);
}

#[test]
fn cleanup_reverts_then_deletes_owned_paths_and_prefixed_temp_entries() {
    let fx = installed();
    let deletes = used(&fx);
    let r = cleanup(&fx);
    assert_eq!(r.reverted.reverted, [EntryId(2), EntryId(1)]);
    assert_eq!(r.done, as_deletes(&deletes));
    assert!(r.is_complete() && !r.deletes_skipped);
    assert_eq!(
        (fx.fake.get(&slot(1)), fx.fake.get(&slot(2))),
        (s("orig"), None)
    );
    assert!(deletes.iter().all(|p| p.symlink_metadata().is_err()));
    assert!(fx.paths.temp_dir().join("other.tmp").exists());
}

#[test]
fn cleanup_keeps_everything_when_a_revert_fails() {
    let fx = installed();
    let deletes = used(&fx);
    fx.fake.fail_next(FakeOp::Restore, &slot(1));
    let r = cleanup(&fx);
    assert!(r.deletes_skipped && r.done.is_empty() && !r.is_complete());
    assert_eq!(r.reverted.failed[0].id, EntryId(1));
    assert!(deletes.iter().all(|p| p.exists()));
    // The ledger still records the change that is owed, and only that one.
    let left: Vec<EntryId> = Ledger::inspect(&fx.paths)
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert_eq!(left, [EntryId(1)]);
    let again = cleanup(&fx);
    assert!(again.is_complete(), "{again:?}");
    assert_eq!(again.reverted.reverted, [EntryId(1)]);
    assert_eq!(fx.fake.get(&slot(1)), s("orig"));
    assert!(deletes.iter().all(|p| p.symlink_metadata().is_err()));
}

#[test]
fn cleanup_finishes_after_a_crash_mid_revert() {
    let fx = installed();
    let deletes = used(&fx);
    fx.fake.panic_after_next(FakeOp::Restore, &slot(2));
    assert!(catch_unwind(AssertUnwindSafe(|| cleanup(&fx))).is_err());
    // The process died before the ledger file was updated: both changes are still recorded,
    // and nothing was deleted.
    assert_eq!(Ledger::inspect(&fx.paths).unwrap().len(), 2);
    assert!(deletes.iter().all(|p| p.exists()));
    let calls = fx.fake.calls().len();
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    // Slot 2 was put back before the crash: it holds entry 2's before-state, so entry 2 is
    // restored again (which changes nothing) and reported as reverted; then slot 1 is restored.
    assert_eq!(r.reverted.reverted, [EntryId(2), EntryId(1)]);
    assert_eq!(r.reverted.skipped, []);
    assert_eq!(
        fx.fake.calls()[calls..],
        [
            FakeOp::IsApplied,
            FakeOp::IsApplied,
            FakeOp::Restore,
            FakeOp::IsApplied,
            FakeOp::Restore
        ]
    );
    assert_eq!(
        (fx.fake.get(&slot(1)), fx.fake.get(&slot(2))),
        (s("orig"), None)
    );
    assert!(deletes.iter().all(|p| p.symlink_metadata().is_err()));
}

/// Two entries on one setting: `orig` → `a` → `b`. The clean uninstall dies right after the
/// restore of `b` put `a` back. The next run still ends with `orig`, an empty ledger and a
/// complete uninstall.
#[test]
fn cleanup_restores_the_original_value_after_a_crash_mid_revert_of_one_setting() {
    let fx = installed();
    let t = slot(1);
    fx.fake.set(&t, s("orig"));
    let mut l = fx.open();
    l.apply("g", set(&t, "a")).unwrap();
    l.apply("g", set(&t, "b")).unwrap();
    drop(l);
    fx.fake.panic_after_next(FakeOp::Restore, &t);
    assert!(catch_unwind(AssertUnwindSafe(|| cleanup(&fx))).is_err());
    assert_eq!(fx.fake.get(&t), s("a"));
    assert_eq!(Ledger::inspect(&fx.paths).unwrap().len(), 2);
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert_eq!(r.reverted.reverted, [EntryId(2), EntryId(1)]);
    assert_eq!(r.reverted.skipped, []);
    assert_eq!(fx.fake.get(&t), s("orig"));
    assert_eq!(Ledger::inspect(&fx.paths).unwrap(), []);
    assert!(!Ledger::file_path(&fx.paths).exists());
}

#[test]
fn cleanup_refuses_to_delete_when_the_ledger_is_unreadable() {
    let fx = installed();
    let deletes = used(&fx);
    let file = Ledger::file_path(&fx.paths);
    let readable = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"{").unwrap();
    assert!(matches!(
        run_cleanup(&fx.paths, Box::new(fx.fake.clone()), |_| Ok(())),
        Err(LedgerError::Corrupt { .. })
    ));
    assert!(matches!(
        plan_cleanup(&fx.paths),
        Err(LedgerError::Corrupt { .. })
    ));
    assert!(deletes.iter().all(|p| p.exists()));
    assert_eq!(std::fs::read(&file).unwrap(), b"{");

    // A newer build's ledger that records the same two changes: nothing is reverted or
    // deleted, and the file stays as it is.
    let mut newer: serde_json::Value = serde_json::from_slice(&readable).unwrap();
    newer["format"] = (Ledger::FORMAT + 1).into();
    let newer = serde_json::to_vec(&newer).unwrap();
    std::fs::write(&file, &newer).unwrap();
    let calls = fx.fake.calls().len();
    assert!(matches!(
        run_cleanup(&fx.paths, Box::new(fx.fake.clone()), |_| Ok(())),
        Err(LedgerError::UnsupportedFormat { .. })
    ));
    assert!(matches!(
        plan_cleanup(&fx.paths),
        Err(LedgerError::UnsupportedFormat { .. })
    ));
    assert!(deletes.iter().all(|p| p.exists()));
    assert_eq!(fx.fake.calls().len(), calls);
    assert_eq!(std::fs::read(&file).unwrap(), newer);
}

/// A shared temp folder that is there but cannot be listed is a failed step, not "nothing to
/// delete", and not a reason to keep the app's own folders: the revert and the deletes of the
/// owned folders still run, and the uninstall is reported incomplete.
#[test]
fn cleanup_reports_an_unlistable_temp_folder_and_still_deletes_the_owned_folders() {
    let fx = installed();
    used(&fx);
    let temp = fx.paths.temp_dir().to_path_buf();
    std::fs::remove_dir_all(&temp).unwrap();
    std::fs::write(&temp, b"not a folder").unwrap();
    let owned = as_deletes(fx.paths.owned_paths());
    let list_temp = CleanupAction::ListTemp(temp.clone());
    let plan = plan_cleanup(&fx.paths).unwrap();
    assert_eq!(plan[2..plan.len() - 1], owned);
    assert_eq!(plan.last(), Some(&list_temp));

    let r = cleanup(&fx);
    assert_eq!(r.reverted.reverted, [EntryId(2), EntryId(1)]);
    assert_eq!(r.done, owned);
    assert_eq!(
        r.failed.iter().map(|(step, _)| step).collect::<Vec<_>>(),
        [&list_temp]
    );
    assert!(
        r.failed[0].1.starts_with("read_dir failed for "),
        "{}",
        r.failed[0].1
    );
    assert!(!r.is_complete() && !r.deletes_skipped);
    assert_eq!(
        (fx.fake.get(&slot(1)), fx.fake.get(&slot(2))),
        (s("orig"), None)
    );
    assert!(
        fx.paths
            .owned_paths()
            .iter()
            .all(|p| p.symlink_metadata().is_err())
    );
    assert_eq!(Ledger::inspect(&fx.paths).unwrap(), []);
    assert_eq!(std::fs::read(&temp).unwrap(), b"not a folder");
}

#[cfg(unix)]
#[test]
fn cleanup_removes_links_but_not_what_they_point_to() {
    let fx = installed();
    let outside = fx.root().join("elsewhere");
    for (sub, file) in [("cache", "keep.bin"), ("config", "keep.toml")] {
        std::fs::create_dir_all(outside.join(sub)).unwrap();
        std::fs::write(outside.join(sub).join(file), b"x").unwrap();
    }
    std::fs::create_dir_all(fx.paths.cache_dir().parent().unwrap()).unwrap();
    std::fs::create_dir_all(fx.paths.config_dir().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(outside.join("cache"), fx.paths.cache_dir()).unwrap();
    std::os::unix::fs::symlink(outside.join("config"), fx.paths.config_dir()).unwrap();
    // The links lead somewhere, so the checks below cannot pass for want of a target.
    assert!(fx.paths.cache_dir().join("keep.bin").exists());
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert!(
        fx.paths
            .owned_paths()
            .iter()
            .all(|p| p.symlink_metadata().is_err())
    );
    assert!(outside.join("cache").join("keep.bin").exists());
    assert!(outside.join("config").join("keep.toml").exists());
}

/// A junction is the folder link Windows makes without privilege: the settings folder itself
/// (an owned path) and the cache folder inside the local one lead to another drive.
#[cfg(windows)]
#[test]
fn cleanup_removes_junctions_but_not_what_they_point_to() {
    let fx = installed();
    let outside = fx.root().join("elsewhere");
    for (sub, file) in [("cache", "keep.bin"), ("config", "keep.toml")] {
        std::fs::create_dir_all(outside.join(sub)).unwrap();
        std::fs::write(outside.join(sub).join(file), b"x").unwrap();
    }
    std::fs::create_dir_all(fx.paths.cache_dir().parent().unwrap()).unwrap();
    std::fs::create_dir_all(fx.paths.config_dir().parent().unwrap()).unwrap();
    junction(&outside.join("cache"), fx.paths.cache_dir()).expect("a junction needs no privilege");
    junction(&outside.join("config"), fx.paths.config_dir())
        .expect("a junction needs no privilege");
    assert!(fx.paths.config_dir().join("keep.toml").exists());
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert!(
        fx.paths
            .owned_paths()
            .iter()
            .all(|p| p.symlink_metadata().is_err())
    );
    assert!(outside.join("cache").join("keep.bin").exists());
    assert!(outside.join("config").join("keep.toml").exists());
}

/// A folder symbolic link as an owned path, and a file symbolic link as a temp entry: each
/// link is removed the way Windows removes that kind, and the targets stay.
#[cfg(windows)]
#[test]
fn cleanup_removes_windows_symlinks_but_not_what_they_point_to() {
    let fx = installed();
    let outside = fx.root().join("elsewhere");
    std::fs::create_dir_all(outside.join("config")).unwrap();
    std::fs::write(outside.join("config").join("keep.toml"), b"x").unwrap();
    std::fs::write(outside.join("keep.tmp"), b"x").unwrap();
    std::fs::create_dir_all(fx.paths.config_dir().parent().unwrap()).unwrap();
    let temp_link = fx.paths.temp_dir().join(format!("{TEMP_PREFIX}link.tmp"));
    let made = std::os::windows::fs::symlink_dir(outside.join("config"), fx.paths.config_dir())
        .and_then(|()| std::os::windows::fs::symlink_file(outside.join("keep.tmp"), &temp_link));
    if let Err(e) = made {
        // CI runners run as an administrator, who may create symbolic links: a failure there is
        // a broken test, not a reason to skip it.
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "cannot create symbolic links on CI: {e}"
        );
        eprintln!("skipped: cannot create symbolic links here: {e}");
        return;
    }
    assert!(fx.paths.config_dir().join("keep.toml").exists() && temp_link.exists());
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert!(r.done.contains(&CleanupAction::Delete(temp_link.clone())));
    assert!(
        fx.paths
            .owned_paths()
            .iter()
            .all(|p| p.symlink_metadata().is_err())
    );
    assert!(temp_link.symlink_metadata().is_err());
    assert!(outside.join("config").join("keep.toml").exists());
    assert!(outside.join("keep.tmp").exists());
}

/// Makes `link` a junction to the folder `target`.
#[cfg(windows)]
fn junction(target: &std::path::Path, link: &std::path::Path) -> std::io::Result<()> {
    let status = std::process::Command::new("cmd")
        .arg("/C")
        .arg("mklink")
        .arg("/J")
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("mklink /J failed: {status}")))
    }
}

/// The app's folders in the data folder go, then the data folder itself, which that left
/// empty; the executable and the marker next to it stay.
#[test]
fn portable_cleanup_deletes_only_the_data_folder() {
    let fx = portable();
    std::fs::create_dir_all(fx.paths.cache_dir()).unwrap();
    let exe = fx.root().join("bin").join("app.exe");
    std::fs::write(&exe, b"exe").unwrap();
    let root = fx.paths.owned_paths()[0].clone();
    let r = cleanup(&fx);
    assert_eq!(
        r.done,
        [
            CleanupAction::Delete(fx.paths.cache_dir().to_path_buf()),
            CleanupAction::RemoveIfEmpty(root.clone())
        ]
    );
    assert!(root.symlink_metadata().is_err());
    assert!(exe.exists() && fx.root().join("bin").join(PORTABLE_MARKER).exists());
    assert_eq!(fx.fake.calls(), []);
}

/// A temp entry of the portable layout lives in the app's temp folder, which is deleted as a
/// whole: the entry is not listed again on its own.
#[test]
fn portable_temp_entries_go_with_the_temp_folder() {
    let fx = portable();
    std::fs::create_dir_all(fx.paths.temp_dir()).unwrap();
    let item = fx.paths.temp_dir().join(format!("{TEMP_PREFIX}1.tmp"));
    std::fs::write(&item, b"x").unwrap();
    let want = [
        CleanupAction::Delete(fx.paths.temp_dir().to_path_buf()),
        CleanupAction::RemoveIfEmpty(fx.paths.owned_paths()[0].clone()),
    ];
    assert_eq!(plan_cleanup(&fx.paths).unwrap(), want);
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert_eq!(r.done, want);
    assert!(item.symlink_metadata().is_err());
}

/// A plain file where the portable data folder would be is someone else's: nothing is
/// planned for it, and it stays byte for byte.
#[test]
fn portable_cleanup_leaves_a_file_named_like_the_data_folder() {
    let fx = portable();
    let root = fx.paths.owned_paths()[0].clone();
    std::fs::write(&root, b"user file").unwrap();
    assert_eq!(plan_cleanup(&fx.paths).unwrap(), []);
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert_eq!(r.done, []);
    assert_eq!(std::fs::read(&root).unwrap(), b"user file");
    assert_eq!(fx.fake.calls(), []);
}

/// A portable data folder that is a link to another drive is treated like any owned link:
/// only the link goes, and the app's folders behind it are not reached through it.
#[cfg(unix)]
#[test]
fn portable_cleanup_removes_a_linked_data_folder_but_not_what_it_points_to() {
    let fx = portable();
    let root = fx.paths.owned_paths()[0].clone();
    let outside = fx.root().join("elsewhere");
    std::fs::create_dir_all(outside.join("cache")).unwrap();
    std::fs::write(outside.join("cache").join("keep.bin"), b"x").unwrap();
    std::os::unix::fs::symlink(&outside, &root).unwrap();
    assert!(fx.paths.cache_dir().join("keep.bin").exists());
    assert_eq!(
        plan_cleanup(&fx.paths).unwrap(),
        [CleanupAction::Delete(root.clone())]
    );
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert!(root.symlink_metadata().is_err());
    assert!(outside.join("cache").join("keep.bin").exists());
}

/// A ledger file in the portable data folder (say one copied from an installed setup) is not
/// read: its changes are not reverted, and one that does not parse is no obstacle either.
#[test]
fn portable_cleanup_never_reads_a_ledger_file_in_the_data_folder() {
    let installed_fx = installed();
    installed_fx
        .open()
        .apply("g", set(&slot(1), "ours"))
        .unwrap();
    let copy = std::fs::read(Ledger::file_path(&installed_fx.paths)).unwrap();
    let cut_off: &[u8] = b"{";
    let fx = portable();
    let file = Ledger::file_path(&fx.paths);
    let want = [
        CleanupAction::Delete(fx.paths.data_dir().to_path_buf()),
        CleanupAction::RemoveIfEmpty(fx.paths.owned_paths()[0].clone()),
    ];
    for text in [copy.as_slice(), cut_off] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, text).unwrap();
        assert_eq!(plan_cleanup(&fx.paths).unwrap(), want);
        let r = cleanup(&fx);
        assert!(r.is_complete(), "{r:?}");
        assert_eq!(r.done, want);
    }
    assert_eq!(fx.fake.calls(), []);
}

/// The portable data folder is a plain `data` folder next to the executable, so it may hold
/// someone else's files: only the folders the app makes there go, and the folder stays.
#[test]
fn portable_cleanup_keeps_foreign_files_in_the_data_folder() {
    let fx = portable();
    fx.paths.ensure_dirs().unwrap();
    let layout = [
        fx.paths.config_dir(),
        fx.paths.data_dir(),
        fx.paths.cache_dir(),
        fx.paths.log_dir(),
        fx.paths.temp_dir(),
    ];
    for dir in layout {
        std::fs::write(dir.join("app.bin"), b"app").unwrap();
    }
    let root = fx.paths.owned_paths()[0].clone();
    std::fs::write(root.join("notes.txt"), b"notes").unwrap();
    std::fs::create_dir_all(root.join("photos")).unwrap();
    std::fs::write(root.join("photos").join("a.jpg"), b"jpeg").unwrap();
    let mut want: Vec<CleanupAction> = layout
        .iter()
        .map(|p| CleanupAction::Delete(p.to_path_buf()))
        .collect();
    want.push(CleanupAction::RemoveIfEmpty(root.clone()));
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert_eq!(r.done, want);
    assert!(layout.iter().all(|p| p.symlink_metadata().is_err()));
    assert_eq!(std::fs::read(root.join("notes.txt")).unwrap(), b"notes");
    assert_eq!(
        std::fs::read(root.join("photos").join("a.jpg")).unwrap(),
        b"jpeg"
    );
    assert!(root.is_dir());
    assert_eq!(fx.fake.calls(), []);
}

#[test]
fn cleanup_twice_is_harmless() {
    let fx = installed();
    used(&fx);
    assert!(cleanup(&fx).is_complete());
    let again = cleanup(&fx);
    assert!(again.is_complete() && again.done.is_empty() && again.reverted.reverted.is_empty());
}

#[test]
fn macos_cleanup_clears_the_preferences_domain_before_deleting_the_plist() {
    let fx = macos();
    let plist = fx.paths.preferences_file().unwrap().to_path_buf();
    std::fs::create_dir_all(plist.parent().unwrap()).unwrap();
    std::fs::write(&plist, b"plist").unwrap();
    let plan = plan_cleanup(&fx.paths).unwrap();
    assert_eq!(
        plan,
        [
            CleanupAction::ClearDomain(BUNDLE_ID.into()),
            CleanupAction::Delete(plist.clone())
        ]
    );
    let r = cleanup(&fx);
    assert!(r.is_complete() && r.done == plan);
    assert_eq!(fx.fake.calls(), [FakeOp::ClearDomain]);
    assert!(!plist.exists());
}

/// An earlier copy's temporary entries (up to 0.7.1, PRD Q1) go with the app's own; its release
/// files stay, as the current ones do.
#[test]
fn cleanup_deletes_an_earlier_copys_temp_entries_too() {
    let fx = installed();
    let temp = fx.paths.temp_dir();
    let current = temp.join(format!("{TEMP_PREFIX}1.tmp"));
    let earlier = temp.join(format!("{EARLIER_TEMP_PREFIX}update-0.7.1-a1b2"));
    let release = temp.join(format!("{EARLIER_TEMP_PREFIX}setup-0.7.1-windows-x64.exe"));
    std::fs::write(&current, b"x").unwrap();
    std::fs::create_dir_all(earlier.join("inner")).unwrap();
    std::fs::write(&release, b"x").unwrap();
    let mut want = vec![current.clone(), earlier.clone()];
    want.sort();
    assert_eq!(plan_cleanup(&fx.paths).unwrap(), as_deletes(&want));
    let r = cleanup(&fx);
    assert!(r.is_complete(), "{r:?}");
    assert!(current.symlink_metadata().is_err() && earlier.symlink_metadata().is_err());
    assert!(release.exists());
}

/// After a move that failed, the app runs on the earlier folder (`AppPaths::detect`), and its
/// clean removal deletes that folder as one of its own.
#[test]
fn cleanup_deletes_the_earlier_folder_the_app_runs_on() {
    let fx = installed();
    let local = fx.paths.earlier_places()[1].clone();
    std::fs::create_dir_all(local.earlier.join("cache")).unwrap();
    std::fs::write(local.earlier.join("cache").join("thumb.bin"), b"x").unwrap();
    let paths = fx.paths.clone().keep_unmoved_earlier_places();
    assert_eq!(paths.cache_dir(), local.earlier.join("cache"));
    assert_eq!(
        plan_cleanup(&paths).unwrap(),
        [CleanupAction::Delete(local.earlier.clone())]
    );
    let r = run_cleanup(&paths, Box::new(fx.fake.clone()), |_| Ok(())).unwrap();
    assert!(r.is_complete(), "{r:?}");
    assert!(local.earlier.symlink_metadata().is_err());
    assert!(local.current.symlink_metadata().is_err());
}
