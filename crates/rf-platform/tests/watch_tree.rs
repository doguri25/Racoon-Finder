//! A watch over a whole tree, in folders of the tests' own.
//!
//! Nothing here goes by how long the system takes: what is to come is waited for, and what is not to come
//! is looked for once something later has come.

use std::io;
use std::path::Path;

use rf_platform::{HAS_HISTORY, watch_tree};

#[test]
fn what_is_no_folder_cannot_be_watched() {
    let t = tempfile::tempdir().unwrap();
    let file = t.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    let kind = |path: &Path| {
        let watch = watch_tree(path, Vec::new(), None, Box::new(|_, _| {}));
        watch.unwrap_err().kind()
    };
    if cfg!(any(windows, target_os = "macos")) {
        assert_eq!(kind(&t.path().join("missing")), io::ErrorKind::NotFound);
        assert_eq!(kind(&file), io::ErrorKind::NotADirectory);
        assert_eq!(kind(Path::new("relative")), io::ErrorKind::InvalidInput);
    } else {
        assert_eq!(kind(t.path()), io::ErrorKind::Unsupported);
    }
    assert_eq!(HAS_HISTORY, cfg!(target_os = "macos"));
}

#[cfg(any(windows, target_os = "macos"))]
mod watched {
    use std::collections::HashSet;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant};

    use rf_core::VPath;
    use rf_platform::{TreeEvent, TreeMark, TreeWatch, watch_tree};
    use tempfile::TempDir;

    /// How long something may take that is sure to come.
    const PATIENCE: Duration = Duration::from_secs(60);

    type Call = (Vec<TreeEvent>, Option<TreeMark>);

    struct Watched {
        watch: TreeWatch,
        told: Receiver<Call>,
        /// The last mark that came.
        mark: Option<TreeMark>,
    }

    impl Watched {
        /// A watch whose first call has come.
        fn new(root: &Path, leave_out: Vec<PathBuf>, since: Option<TreeMark>) -> Watched {
            let (calls, told) = mpsc::channel();
            let tell = Box::new(move |events, mark| {
                let _ = calls.send((events, mark));
            });
            let watch = watch_tree(root, leave_out, since, tell).unwrap();
            let mark = None;
            let mut watched = Watched { watch, told, mark };
            let (events, mark) = watched.next().expect("the first call");
            assert!(
                events.is_empty() || events == [TreeEvent::Lost],
                "{events:?}"
            );
            assert_eq!(mark.is_some(), cfg!(target_os = "macos"));
            watched
        }

        fn of(root: &Path) -> Watched {
            Watched::new(root, Vec::new(), None)
        }

        fn next(&mut self) -> Option<Call> {
            let call = self.told.recv_timeout(PATIENCE).ok()?;
            self.mark = call.1;
            Some(call)
        }

        /// All that is told until `is_it` says so of an event, that one among them.
        fn until(&mut self, mut is_it: impl FnMut(&TreeEvent) -> bool) -> Vec<TreeEvent> {
            let deadline = Instant::now() + PATIENCE;
            let mut all = Vec::new();
            while Instant::now() < deadline {
                let Some((events, _)) = self.next() else {
                    break;
                };
                let done = events.iter().any(&mut is_it);
                all.extend(events);
                if done {
                    return all;
                }
            }
            panic!("it did not come; what came: {all:?}");
        }
    }

    /// Whether who takes `event` in looks at `path`.
    fn is_looked_at(event: &TreeEvent, path: &Path) -> bool {
        match event {
            TreeEvent::Changed(changed) => changed == path,
            TreeEvent::Renamed { from, to } => from == path || to == path,
            TreeEvent::Below(folder) => path.starts_with(folder),
            TreeEvent::Lost => true,
            TreeEvent::CaughtUp | TreeEvent::Ended => false,
        }
    }

    fn names(event: &TreeEvent) -> Vec<&Path> {
        match event {
            TreeEvent::Changed(path) | TreeEvent::Below(path) => vec![path],
            TreeEvent::Renamed { from, to } => vec![from, to],
            TreeEvent::Lost | TreeEvent::CaughtUp | TreeEvent::Ended => Vec::new(),
        }
    }

    /// A folder with `folders` in it, whose making no watch tells of: the system has told all of that
    /// before this returns.
    fn tree(folders: &[&str]) -> TempDir {
        let t = tempfile::tempdir().unwrap();
        for folder in folders {
            fs::create_dir_all(t.path().join(folder)).unwrap();
        }
        let mut before = Watched::of(t.path());
        let last = t.path().join("last");
        fs::write(&last, b"").unwrap();
        before.until(|event| is_looked_at(event, &last));
        t
    }

    #[test]
    fn a_file_made_deep_below_is_told() {
        let t = tree(&["a/b/c/d"]);
        let mut watched = Watched::of(t.path());
        let file = t.path().join("a").join("b").join("c").join("d").join("new");
        fs::write(&file, b"x").unwrap();
        watched.until(|event| is_looked_at(event, &file));
        // And when it goes again.
        fs::remove_file(&file).unwrap();
        watched.until(|event| is_looked_at(event, &file));
    }

    #[cfg(windows)]
    #[test]
    fn a_rename_tells_both_names() {
        let t = tree(&["a"]);
        let (old, new) = (
            t.path().join("a").join("old"),
            t.path().join("a").join("new"),
        );
        fs::write(&old, b"x").unwrap();
        let mut watched = Watched::of(t.path());
        fs::rename(&old, &new).unwrap();
        let renamed = TreeEvent::Renamed { from: old, to: new };
        watched.until(|event| *event == renamed || *event == TreeEvent::Lost);
    }

    /// The system tells nothing of what is in it, and it may come onto a name that was known.
    #[test]
    fn a_folder_that_was_moved_here_is_looked_through() {
        let t = tree(&["a/folder/deep", "b"]);
        fs::write(
            t.path().join("a").join("folder").join("deep").join("x"),
            b"x",
        )
        .unwrap();
        let mut watched = Watched::of(t.path());
        let to = t.path().join("b").join("folder");
        fs::rename(t.path().join("a").join("folder"), &to).unwrap();
        let inside = to.join("deep").join("x");
        watched.until(|event| {
            matches!(event, TreeEvent::Below(_) | TreeEvent::Lost) && is_looked_at(event, &inside)
        });
    }

    #[test]
    fn what_is_left_out_is_not_told() {
        // More than the system takes at once.
        let folders: Vec<String> = (0..10).map(|n| format!("out{n}/in")).collect();
        let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
        let t = tree(&folders);
        let left_out: Vec<PathBuf> = (0..10).map(|n| t.path().join(format!("out{n}"))).collect();
        let mut watched = Watched::new(t.path(), left_out.clone(), None);
        for folder in &left_out {
            fs::write(folder.join("in").join("x"), b"x").unwrap();
            fs::create_dir(folder.join("new")).unwrap();
        }
        let after = t.path().join("after");
        fs::write(&after, b"x").unwrap();
        let events = watched.until(|event| is_looked_at(event, &after));
        for path in events.iter().flat_map(names) {
            let is_out = left_out.iter().any(|folder| path.starts_with(folder));
            assert!(!is_out, "{}", path.display());
        }
    }

    #[test]
    fn ten_thousand_files_are_all_told_or_lost() {
        const FOLDERS: usize = 10;
        const EACH: usize = 1000;

        let folders: Vec<String> = (0..FOLDERS).map(|n| format!("f{n}")).collect();
        let t = tree(&folders.iter().map(String::as_str).collect::<Vec<_>>());
        let mut watched = Watched::of(t.path());
        let mut left = HashSet::new();
        for folder in &folders {
            for file in 0..EACH {
                let file = t.path().join(folder).join(format!("{file}"));
                fs::write(&file, b"").unwrap();
                left.insert(file);
            }
        }
        watched.until(|event| {
            match event {
                TreeEvent::Changed(path) => {
                    left.remove(path);
                }
                TreeEvent::Below(folder) => left.retain(|path| !path.starts_with(folder)),
                TreeEvent::Lost => left.clear(),
                _ => {}
            }
            left.is_empty()
        });
    }

    /// Windows renames no folder in which something is open: only the top one is.
    #[test]
    fn a_folder_below_can_be_renamed_while_watched() {
        let t = tree(&["a/b"]);
        let mut watched = Watched::of(t.path());
        let (old, new) = (t.path().join("a"), t.path().join("z"));
        fs::rename(&old, &new).unwrap();
        watched.until(|event| is_looked_at(event, &new));
        let file = new.join("b").join("x");
        fs::write(&file, b"x").unwrap();
        watched.until(|event| is_looked_at(event, &file));
    }

    /// On Windows by the watch letting go of it: see [`TreeWatch`].
    #[test]
    fn a_folder_above_can_be_renamed_while_watched() {
        let t = tree(&["old/a"]);
        let (old, new) = (t.path().join("old"), t.path().join("new"));
        let mut watched = Watched::of(&old.join("a"));
        let [from, to] = [&old, &new].map(|path| VPath::local(path).unwrap());
        rf_platform::rename_no_replace(&from, &to).unwrap();
        let events = watched.until(|event| *event == TreeEvent::Ended);
        assert_eq!(events.last(), Some(&TreeEvent::Ended));
    }

    #[test]
    fn dropping_it_tells_no_more() {
        let t = tree(&["a"]);
        let mut watched = Watched::of(t.path());
        let first = t.path().join("a").join("1");
        fs::write(&first, b"x").unwrap();
        watched.until(|event| is_looked_at(event, &first));
        let Watched { watch, told, .. } = watched;
        drop(watch);
        let before = told.try_iter().count();
        // Another watch tells when the first one would have.
        let mut other = Watched::of(t.path());
        let second = t.path().join("a").join("2");
        fs::write(&second, b"x").unwrap();
        other.until(|event| is_looked_at(event, &second));
        assert_eq!(told.try_iter().count(), 0, "after {before}");
        // Who was told is gone with the watch.
        assert!(matches!(
            told.recv_timeout(PATIENCE),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    /// Many watches that come and go, each in the middle of something.
    #[test]
    fn it_can_be_dropped_at_any_time() {
        let t = tree(&["a"]);
        for round in 0..50 {
            let watched = Watched::of(t.path());
            fs::write(t.path().join("a").join(format!("{round}")), b"x").unwrap();
            drop(watched);
        }
    }

    #[cfg(target_os = "macos")]
    mod history {
        use super::*;

        /// Waits until the history is over and `path` has been told, in whatever order: what is still on
        /// its way through the system as the watch starts comes after the history.
        fn until_caught_up_with(watched: &mut Watched, path: &Path) {
            let (mut is_over, mut is_told) = (false, false);
            watched.until(|event| {
                is_over |= *event == TreeEvent::CaughtUp;
                is_told |= is_looked_at(event, path);
                is_over && is_told
            });
        }

        /// Writes `name` and waits for it, and gives the mark that came with it.
        fn told_of(watched: &mut Watched, root: &Path, name: &str) -> TreeMark {
            let file = root.join(name);
            fs::write(&file, b"x").unwrap();
            watched.until(|event| is_looked_at(event, &file));
            watched.mark.expect("a mark")
        }

        #[test]
        fn what_changed_meanwhile_is_told_from_the_mark() {
            let t = tree(&["a"]);
            let mut watched = Watched::of(t.path());
            let mark = told_of(&mut watched, t.path(), "a/seen");
            drop(watched);
            let meanwhile = t.path().join("a").join("meanwhile");
            fs::write(&meanwhile, b"x").unwrap();

            let mut again = Watched::new(t.path(), Vec::new(), Some(mark));
            until_caught_up_with(&mut again, &meanwhile);
            assert!(again.mark.unwrap().event >= mark.event);
            // And it goes on.
            told_of(&mut again, t.path(), "a/later");
        }

        #[test]
        fn another_journal_is_lost() {
            let t = tree(&[]);
            let mut watched = Watched::of(t.path());
            let mark = told_of(&mut watched, t.path(), "x");
            drop(watched);
            let mut other = mark;
            other.journal[0] ^= 1;
            let (calls, told) = mpsc::channel();
            let tell = Box::new(move |events, mark| {
                let _ = calls.send((events, mark));
            });
            let _watch = watch_tree(t.path(), Vec::new(), Some(other), tell).unwrap();
            let (events, now): Call = told.recv_timeout(PATIENCE).unwrap();
            assert_eq!(events, [TreeEvent::Lost]);
            assert_eq!(now.unwrap().journal, mark.journal);
            assert!(now.unwrap().event >= mark.event);
        }

        /// From a mark between two batches the second one comes again.
        #[test]
        fn the_mark_comes_with_the_batch_it_belongs_to() {
            let t = tree(&["a"]);
            let mut watched = Watched::of(t.path());
            let between = told_of(&mut watched, t.path(), "a/first");
            let after = told_of(&mut watched, t.path(), "a/second");
            assert!(after.event > between.event);
            drop(watched);

            let mut again = Watched::new(t.path(), Vec::new(), Some(between));
            assert_eq!(again.mark, Some(between));
            let second = t.path().join("a").join("second");
            until_caught_up_with(&mut again, &second);
        }

        #[test]
        fn a_quiet_folder_has_a_mark_too() {
            let t = tree(&[]);
            // `Watched::new` has asked for it.
            let first = Watched::of(t.path()).mark.expect("a mark");
            let second = Watched::of(t.path()).mark.expect("a mark");
            assert_eq!(first.journal, second.journal);
            assert!(second.event >= first.event);
        }
    }
}
