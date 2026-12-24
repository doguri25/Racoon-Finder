use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rf_core::{Error, ErrorKind, Scheme, VPath};
use rf_platform::{DirEvent, rename_no_replace, watch_dir};

#[test]
fn reports_a_new_file() {
    let t = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let _w = watch_dir(
        &VPath::local(t.path()).unwrap(),
        Box::new(move |e| {
            let _ = tx.send(e);
        }),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(t.path().join("a.txt"), b"x").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut seen = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(DirEvent::Changed(n) | DirEvent::Renamed { to: n, .. }) if n == "a.txt" => {
                seen = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(seen, "no event for a.txt");
}

#[test]
fn missing_dir_is_not_found() {
    let t = tempfile::tempdir().unwrap();
    let missing = VPath::local(t.path().join("missing")).unwrap();
    assert_eq!(
        watch_dir(&missing, Box::new(|_| {})).unwrap_err().kind(),
        ErrorKind::NotFound
    );
}

/// Reads events until `found` says yes, for at most 10 seconds, so that a missing event fails
/// the test and does not hang it.
fn recv_until(rx: &mpsc::Receiver<DirEvent>, mut found: impl FnMut(&DirEvent) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(event) if found(&event) => return true,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    false
}

/// Runs `work` on another thread and fails the test, instead of hanging it, when `work` does not
/// finish within 30 seconds.
fn finishes_in_time(work: impl FnOnce() + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        work();
        let _ = tx.send(());
    });
    if let Err(e) = rx.recv_timeout(Duration::from_secs(30)) {
        panic!("the work did not finish: {e}");
    }
}

fn watch_channel(dir: &std::path::Path) -> (rf_platform::DirWatch, mpsc::Receiver<DirEvent>) {
    let (tx, rx) = mpsc::channel();
    let watch = watch_dir(
        &VPath::local(dir).unwrap(),
        Box::new(move |e| {
            let _ = tx.send(e);
        }),
    )
    .unwrap();
    (watch, rx)
}

/// A change made the moment `watch_dir` returns is reported: the watch is in place by then
/// (on Windows the first `ReadDirectoryChangesW` is, and an inotify watch is at once). Not
/// pinned for `FSEvents`, which only says that it reports changes after its stream started.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_change_right_after_the_start_is_reported() {
    let t = tempfile::tempdir().unwrap();
    // Many rounds: a watch that returned before it was in place would miss some of them.
    for round in 0..20 {
        let dir = t.path().join(format!("w{round}"));
        std::fs::create_dir(&dir).unwrap();
        let (_watch, rx) = watch_channel(&dir);
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        let seen = recv_until(
            &rx,
            |event| matches!(event, DirEvent::Changed(n) | DirEvent::Renamed { to: n, .. } if n == "a.txt"),
        );
        assert!(seen, "round {round}: no event for a file made at once");
    }
}

/// Windows renames no folder that has something open in it, and a watched folder is open: the watches of
/// this program are not in the way of its own rename.
#[test]
fn a_folder_above_a_watched_one_can_be_renamed() {
    let t = tempfile::tempdir().unwrap();
    let (old, new) = (t.path().join("old"), t.path().join("new"));
    let deep = old.join("a").join("b");
    std::fs::create_dir_all(&deep).unwrap();
    let (_above, _) = watch_channel(t.path());
    let (_itself, _) = watch_channel(&old);
    let (_below, _) = watch_channel(&old.join("a"));
    let (_deep, rx) = watch_channel(&deep);
    if cfg!(windows) {
        // What it is about: a rename that knows nothing of the watches is refused.
        let refused = std::fs::rename(&old, &new).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    }
    let path = |path: &std::path::Path| VPath::local(path).unwrap();
    rename_no_replace(&path(&old), &path(&new)).unwrap();
    assert!(new.join("a").join("b").is_dir());
    if cfg!(windows) {
        assert!(recv_until(&rx, |event| *event == DirEvent::Ended));
    }
}

/// A rename that fails all the same leaves the watches as they were: each says that it may have missed
/// something, and goes on.
#[cfg(windows)]
#[test]
fn a_watch_goes_on_after_a_rename_that_failed() {
    let t = tempfile::tempdir().unwrap();
    let old = t.path().join("old");
    let (watched, other) = (old.join("watched"), old.join("other"));
    std::fs::create_dir_all(&watched).unwrap();
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("open"), "").unwrap();
    let (_watch, rx) = watch_channel(&watched);
    // Open as another program has it.
    let open = std::fs::File::open(other.join("open")).unwrap();
    let path = |path: &std::path::Path| VPath::local(path).unwrap();
    let to = path(&t.path().join("new"));
    assert!(rename_no_replace(&path(&old), &to).is_err());
    assert!(recv_until(&rx, |event| *event == DirEvent::Overflow));
    std::fs::write(watched.join("later"), "").unwrap();
    let told = DirEvent::Changed("later".into());
    assert!(recv_until(&rx, |event| *event == told));
    drop(open);
    rename_no_replace(&path(&old), &to).unwrap();
    assert!(recv_until(&rx, |event| *event == DirEvent::Ended));
}

/// Watches start and end while folders above them are renamed.
#[test]
fn watches_come_and_go_during_renames() {
    finishes_in_time(|| {
        let t = tempfile::tempdir().unwrap();
        let names = ["one", "two"].map(|name| t.path().join(name));
        std::fs::create_dir_all(names[0].join("in").join("deep")).unwrap();
        let paths = names.each_ref().map(|name| VPath::local(name).unwrap());
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for name in names.iter().chain(&names) {
                scope.spawn(|| {
                    let folder = VPath::local(name.join("in").join("deep")).unwrap();
                    while !done.load(Ordering::SeqCst) {
                        // The folder may be under its other name, but no rename ends the start of a watch.
                        if let Err(error) = watch_dir(&folder, Box::new(|_| {})) {
                            assert!(!error.to_string().contains("before it watched"), "{error}");
                        }
                    }
                });
            }
            for _ in 0..50 {
                // One that a watch begins below at that moment is refused.
                let _ = rename_no_replace(&paths[0], &paths[1]);
                let _ = rename_no_replace(&paths[1], &paths[0]);
            }
            done.store(true, Ordering::SeqCst);
        });
        // None of them is in the way any more.
        if names[0].exists() {
            rename_no_replace(&paths[0], &paths[1]).unwrap();
        }
        rename_no_replace(&paths[1], &paths[0]).unwrap();
    });
}

#[test]
fn a_file_is_not_a_directory() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("f.txt");
    std::fs::write(&file, b"x").unwrap();
    let err = watch_dir(&VPath::local(&file).unwrap(), Box::new(|_| {})).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotADirectory);
    assert!(matches!(err, Error::Io { op: "watch", .. }));
}

#[test]
fn non_local_is_unsupported() {
    let remote = VPath::new(Scheme::Remote, "p", &["x"]).unwrap();
    assert_eq!(
        watch_dir(&remote, Box::new(|_| {})).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn reports_both_names_of_a_rename() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("old.txt"), b"x").unwrap();
    let (_w, rx) = watch_channel(t.path());
    std::thread::sleep(Duration::from_millis(200));
    std::fs::rename(t.path().join("old.txt"), t.path().join("new.txt")).unwrap();
    // Each OS tells both names, as one `Renamed` or as two `Changed`.
    let (mut old_seen, mut new_seen) = (false, false);
    recv_until(&rx, |event| {
        match event {
            DirEvent::Changed(n) => {
                old_seen |= n == "old.txt";
                new_seen |= n == "new.txt";
            }
            DirEvent::Renamed { from, to } => {
                old_seen |= from == "old.txt";
                new_seen |= to == "new.txt";
            }
            DirEvent::Overflow | DirEvent::Ended => {}
        }
        old_seen && new_seen
    });
    assert!(
        old_seen && new_seen,
        "old seen: {old_seen}, new seen: {new_seen}"
    );
}

#[test]
fn ignores_changes_inside_subfolders() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("sub")).unwrap();
    let (_w, rx) = watch_channel(t.path());
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(t.path().join("sub").join("inner.txt"), b"x").unwrap();
    std::fs::write(t.path().join("top.txt"), b"x").unwrap();
    let mut inner_seen = false;
    let top_seen = recv_until(&rx, |event| {
        if let DirEvent::Changed(n) | DirEvent::Renamed { to: n, .. } = event {
            inner_seen |= n == "inner.txt";
            return n == "top.txt";
        }
        false
    });
    assert!(top_seen, "no event for top.txt");
    assert!(!inner_seen, "an event for a file inside a subfolder");
}

#[test]
fn removing_the_folder_ends_the_watch() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("watched");
    std::fs::create_dir(&dir).unwrap();
    let (_w, rx) = watch_channel(&dir);
    std::thread::sleep(Duration::from_millis(200));
    std::fs::remove_dir(&dir).unwrap();
    assert!(
        recv_until(&rx, |event| *event == DirEvent::Ended),
        "no Ended event"
    );
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "an event after Ended"
    );
}

#[test]
fn dropping_a_watch_does_not_hang() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().to_path_buf();
    finishes_in_time(move || {
        // Dropped at once, while the backend is still starting up, and dropped when idle.
        for _ in 0..20 {
            drop(watch_channel(&dir));
        }
        let (watch, _rx) = watch_channel(&dir);
        std::thread::sleep(Duration::from_millis(200));
        drop(watch);
    });
}

#[cfg(windows)]
#[test]
fn no_event_arrives_after_the_drop_returns() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let t = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel();
    let counter = Arc::clone(&calls);
    let watch = watch_dir(
        &VPath::local(t.path()).unwrap(),
        Box::new(move |e| {
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(e);
        }),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(t.path().join("first.txt"), b"x").unwrap();
    assert!(
        recv_until(&rx, |_| true),
        "the watch never reported anything"
    );
    drop(watch);
    let after_drop = calls.load(Ordering::SeqCst);
    for i in 0..10 {
        std::fs::write(t.path().join(format!("later{i}.txt")), b"x").unwrap();
    }
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(calls.load(Ordering::SeqCst), after_drop);
}
