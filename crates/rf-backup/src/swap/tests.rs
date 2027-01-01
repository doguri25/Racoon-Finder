//! Swaps on a disk in memory, where every step can be the last one or fail, and some on a real one.

use std::fs;
use std::rc::Rc;

use super::*;

mod mem;

use super::disk::says_missing;
use mem::{Fails, Mem, Op};

const NOW: i64 = 1_798_761_600;

/// The folders in the memory.
fn dirs() -> Dirs<'static> {
    Dirs {
        config: Path::new("config"),
        data: Path::new("data"),
    }
}

fn files(all: [Option<&str>; 5]) -> Files {
    let bytes = all.map(|text| text.map(|text| text.as_bytes().to_vec()));
    Kept::ALL.into_iter().zip(bytes).collect()
}

/// What there is at first.
fn old() -> Files {
    let old = [
        Some("old"),
        None,
        Some("old theme"),
        Some("old labels"),
        Some("older"),
    ];
    files(old)
}

/// What is to be there.
fn new() -> Files {
    files([
        Some("new"),
        Some("new list"),
        None,
        Some("new labels"),
        None,
    ])
}

/// And what after that.
fn third() -> Files {
    files([Some("third"), None, Some("third theme"), None, None])
}

fn restore(files: Files) -> Next {
    Next {
        why: Why::Restore,
        files,
        took: None,
    }
}

/// The app on a disk in memory.
struct App {
    disk: Mem,
}

impl App {
    /// One with these files.
    fn with(files: &Files) -> App {
        let app = App {
            disk: Mem::new(&["config", "data"]),
        };
        app.write(files);
        app
    }

    /// One with [`old`] that is to become [`new`].
    fn staged() -> App {
        let app = App::with(&old());
        assert!(app.stage(&restore(new())));
        app
    }

    /// The same once more, for another end.
    fn copy(&self) -> App {
        App {
            disk: self.disk.clone(),
        }
    }

    /// As the app itself writes its files.
    fn write(&self, files: &Files) {
        let dirs = dirs();
        let swap = Swap::new(&self.disk, &dirs);
        for (file, bytes) in files {
            self.disk.write(&swap.place(*file), bytes.as_deref());
        }
        self.disk.lose(|_| false);
    }

    fn stage(&self, next: &Next) -> bool {
        self.disk.restart();
        let staged = Swap::new(&self.disk, &dirs()).stage(next, &|| true);
        staged.expect("staged")
    }

    /// The app starts, and a window comes.
    fn start(&self) -> Option<Applied> {
        let applied = self.start_unshown();
        Swap::new(&self.disk, &dirs()).shown().expect("shown");
        applied
    }

    /// The app starts and ends before a window comes.
    fn start_unshown(&self) -> Option<Applied> {
        self.disk.restart();
        self.go_on()
    }

    /// The app starts on the disk as it was told to behave.
    fn go_on(&self) -> Option<Applied> {
        Swap::new(&self.disk, &dirs()).apply(NOW)
    }

    fn files(&self) -> Files {
        let dirs = dirs();
        let swap = Swap::new(&self.disk, &dirs);
        let file = |file| (file, self.disk.file(&swap.place(file)));
        Kept::ALL.into_iter().map(file).collect()
    }

    fn befores(&self) -> Vec<Before> {
        self.disk.restart();
        Swap::new(&self.disk, &dirs()).befores()
    }

    fn read_before(&self, n: u32) -> Files {
        self.disk.restart();
        let read = Swap::new(&self.disk, &dirs()).read_before(n);
        read.expect("read").expect("a state")
    }

    /// The numbers of the earlier states, and what was there in each.
    fn earlier(&self) -> Vec<(u32, Files)> {
        let befores = self.befores().into_iter();
        befores
            .map(|before| (before.n, self.read_before(before.n)))
            .collect()
    }

    /// Whether `files` are there as a whole: in their places, as an earlier state, or to be put in at
    /// the next start.
    fn has(&self, files: &Files) -> bool {
        self.disk.restart();
        let dirs = dirs();
        let swap = Swap::new(&self.disk, &dirs);
        let staged = match swap.plan() {
            Ok(Found::Some(plan)) => swap.files_in(&swap.next, &plan.files).ok(),
            _ => None,
        };
        self.files() == *files
            || staged.is_some_and(|staged| staged == *files)
            || self.earlier().iter().any(|(_, earlier)| earlier == files)
    }

    /// Whether a plan waits.
    fn is_planned(&self) -> bool {
        self.disk
            .file(&Path::new("data").join(RESTORE).join(NEXT).join(PLAN))
            .is_some()
    }

    /// What is in the folder of the swaps.
    fn kept_names(&self) -> Vec<String> {
        self.disk.restart();
        let names = self.disk.names(&Path::new("data").join(RESTORE));
        let names = names.unwrap_or_default().into_iter();
        names
            .map(|name| name.into_string().expect("a text"))
            .collect()
    }
}

/// The app's own way to write a file, in short.
fn put(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("tmp");
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

/// Folders on the real disk, with [`old`] in them.
fn on_disk() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let (config, data) = (dir.path().join("config"), dir.path().join("data"));
    fs::create_dir(&config).expect("made");
    fs::create_dir(&data).expect("made");
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    for (file, bytes) in old() {
        if let Some(bytes) = bytes {
            fs::write(Swap::new(&READER, &dirs).place(file), bytes).expect("written");
        }
    }
    (dir, config, data)
}

fn read_all(dirs: &Dirs<'_>) -> Files {
    let swap = Swap::new(&READER, dirs);
    let file = |file| (file, fs::read(swap.place(file)).ok());
    Kept::ALL.into_iter().map(file).collect()
}

#[test]
fn nothing_staged_is_nothing_done() {
    let (_dir, config, data) = on_disk();
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    assert_eq!(apply(&dirs, NOW, &put), None);
    assert_eq!(befores(&dirs), [] as [Before; 0]);
    shown(&dirs).expect("shown");
    assert!(read_before(&dirs, 1).is_err());
    assert_eq!(read_all(&dirs), old());
    assert!(!data.join(RESTORE).exists(), "nothing is made for it");
    // Nor is it when the app has no folders yet.
    let none = Dirs {
        config: &config.join("none"),
        data: &data.join("none"),
    };
    assert_eq!(apply(&none, NOW, &put), None);
    shown(&none).expect("shown");
    assert!(!none.data.exists());
}

#[test]
fn the_files_change_and_the_old_ones_stay() {
    let (_dir, config, data) = on_disk();
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    assert!(stage(&dirs, &restore(new()), &|| true, &put).expect("staged"));
    assert_eq!(read_all(&dirs), old(), "nothing is changed yet");
    assert_eq!(apply(&dirs, NOW, &put), Some(Applied::Done(Why::Restore)));
    assert_eq!(read_all(&dirs), new());
    shown(&dirs).expect("shown");
    let before = Before {
        n: 1,
        why: Why::Restore,
        at: NOW,
        files: Kept::ALL.to_vec(),
    };
    assert_eq!(befores(&dirs), [before]);
    assert_eq!(read_before(&dirs, 1).expect("read"), old());
    assert_eq!(apply(&dirs, NOW, &put), None);
    let left: Vec<_> = fs::read_dir(data.join(RESTORE)).expect("read").collect();
    assert_eq!(left.len(), 1, "only the old files are kept");

    // And back, by way of a disk as well.
    let next = Next {
        why: Why::Undo,
        files: read_before(&dirs, 1).expect("read"),
        took: Some(1),
    };
    assert!(stage(&dirs, &next, &|| true, &put).expect("staged"));
    assert_eq!(apply(&dirs, NOW, &put), Some(Applied::Done(Why::Undo)));
    assert_eq!(read_all(&dirs), old());
    assert_eq!(befores(&dirs)[0].n, 2);
    assert_eq!(read_before(&dirs, 2).expect("read"), new());
}

#[test]
fn a_real_disk_that_refuses_a_file_gets_the_old_ones_back() {
    let (_dir, config, data) = on_disk();
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    assert!(stage(&dirs, &restore(new()), &|| true, &put).expect("staged"));
    let refused = config.join(Kept::Collections.file_name());
    let trial = data.join(RESTORE).join(TRIAL);
    let was_changed = std::cell::Cell::new(false);
    let applied = apply(&dirs, NOW, &|path, bytes| {
        if path != refused {
            return put(path, bytes);
        }
        was_changed.set(read_all(&dirs)[0] == new()[0] && trial.exists());
        Err(io::ErrorKind::StorageFull.into())
    });
    assert_eq!(applied, Some(Applied::Failed(io::ErrorKind::StorageFull)));
    assert!(was_changed.get(), "the settings were the new ones by then");
    assert_eq!(read_all(&dirs), old());
    let left: Vec<_> = fs::read_dir(data.join(RESTORE)).expect("read").collect();
    assert!(left.is_empty(), "{left:?}");
    assert_eq!(apply(&dirs, NOW, &put), None);
}

#[test]
fn a_file_that_cannot_be_read_stops_it_before_anything_is_changed() {
    let (_dir, config, data) = on_disk();
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    assert!(stage(&dirs, &restore(new()), &|| true, &put).expect("staged"));
    // A folder of that name, which cannot be kept as a file is.
    let in_the_way = config.join(Kept::Collections.file_name());
    fs::create_dir(&in_the_way).expect("made");
    fs::write(in_the_way.join("a"), "").expect("written");
    let restore_dir = data.join(RESTORE);
    let applied = apply(&dirs, NOW, &|path, bytes| {
        assert!(path.starts_with(&restore_dir), "a file is changed");
        put(path, bytes)
    });
    assert!(matches!(applied, Some(Applied::Failed(_))), "{applied:?}");
    assert_eq!(read_all(&dirs), old());
    assert!(in_the_way.join("a").exists());
    assert_eq!(befores(&dirs), [] as [Before; 0]);
    assert_eq!(apply(&dirs, NOW, &put), None);
}

/// A file that is missing and a server that is, by the numbers Windows has for them.
#[test]
fn a_server_that_does_not_answer_is_not_a_missing_file() {
    let coded = io::Error::from_raw_os_error;
    for code in [2, 3, 267] {
        assert!(says_missing(true, &coded(code)), "{code}");
    }
    for code in [5, 15, 32, 53, 64, 67, 121] {
        assert!(!says_missing(true, &coded(code)), "{code}");
    }
    for on_windows in [false, true] {
        assert!(says_missing(on_windows, &io::ErrorKind::NotFound.into()));
        assert!(!says_missing(on_windows, &io::ErrorKind::TimedOut.into()));
    }
    // What the system there is says itself.
    let dir = tempfile::tempdir().expect("a temp dir");
    let error = fs::read(dir.path().join("none")).expect_err("missing");
    assert!(is_missing(&error));
    let error = fs::read_dir(dir.path().join("none").join("a")).expect_err("missing");
    assert!(is_missing(&error));
}

#[test]
fn the_files_have_their_names() {
    let names = Kept::ALL.map(Kept::file_name);
    for (at, name) in names.iter().enumerate() {
        assert!(!names[..at].contains(name));
    }
    let dirs = dirs();
    let swap = Swap::new(&READER, &dirs);
    let of_data = |file| swap.place(file).starts_with(dirs.data);
    assert_eq!(Kept::ALL.map(of_data), [false, false, false, true, true]);
}

#[test]
fn a_file_that_is_to_go_goes() {
    let app = App::with(&old());
    assert!(app.stage(&restore(vec![
        (Kept::Theme, None),
        (Kept::Collections, None)
    ])));
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    let mut without = old();
    without[2].1 = None;
    assert_eq!(app.files(), without);
    // That one was not there is known too.
    let was = vec![
        (Kept::Theme, Some(b"old theme".to_vec())),
        (Kept::Collections, None),
    ];
    assert_eq!(app.read_before(1), was);
}

#[test]
fn a_file_not_named_stays() {
    let app = App::with(&old());
    let next = vec![(Kept::Settings, Some(b"new".to_vec()))];
    assert!(app.stage(&restore(next)));
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    let mut changed = old();
    changed[0].1 = Some(b"new".to_vec());
    assert_eq!(app.files(), changed);
    assert_eq!(app.befores()[0].files, [Kept::Settings]);
}

#[test]
fn the_old_labels_go_with_the_labels() {
    let app = App::with(&old());
    assert!(app.stage(&restore(vec![(Kept::Labels, None)])));
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    assert_eq!(
        app.files()[3..],
        [(Kept::Labels, None), (Kept::LabelsOld, None)]
    );
    assert_eq!(app.read_before(1)[..], old()[3..]);
}

#[test]
fn a_file_named_twice_is_refused() {
    let app = App::with(&old());
    let twice = vec![(Kept::Theme, None), (Kept::Theme, Some(Vec::new()))];
    let staged = Swap::new(&app.disk, &dirs()).stage(&restore(twice), &|| true);
    assert_eq!(
        staged.expect_err("refused").kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(app.start(), None);
}

#[test]
fn half_a_stage_is_thrown_away() {
    for step in 0.. {
        let app = App::with(&old());
        app.disk.restart_and_kill_at(step);
        let staged = Swap::new(&app.disk, &dirs()).stage(&restore(new()), &|| true);
        if !app.disk.was_killed() {
            assert!(staged.expect("staged"));
            assert!(step > 5, "there were steps");
            break;
        }
        let planned = app.is_planned();
        let applied = app.start();
        if planned {
            assert_eq!(applied, Some(Applied::Done(Why::Restore)), "at {step}");
            assert_eq!(app.files(), new());
        } else {
            assert_eq!(applied, None, "at {step}");
            assert_eq!(app.files(), old());
            assert!(app.kept_names().is_empty(), "left at {step}");
        }
    }
}

#[test]
fn a_stage_that_fails_stages_nothing() {
    for step in 0.. {
        let app = App::with(&old());
        app.disk.restart_with(Rc::new(move |at, _, _| at == step));
        let staged = Swap::new(&app.disk, &dirs()).stage(&restore(new()), &|| true);
        if app.disk.asked() <= step {
            break;
        }
        let applied = app.start();
        if staged.is_ok() {
            assert_eq!(applied, Some(Applied::Done(Why::Restore)), "at {step}");
        } else {
            assert_eq!(applied, None, "at {step}");
            assert_eq!(app.files(), old());
        }
    }
}

#[test]
fn a_stage_given_up_is_not_taken() {
    let app = App::with(&old());
    let asked = std::cell::Cell::new(0);
    let staged = Swap::new(&app.disk, &dirs()).stage(&restore(new()), &|| {
        asked.set(asked.get() + 1);
        assert!(!app.is_planned(), "it is asked before the plan is written");
        false
    });
    assert!(!staged.expect("given up"));
    assert_eq!(asked.get(), 1);
    assert_eq!(app.start(), None);
    assert!(app.files() == old() && app.kept_names().is_empty());
}

#[test]
fn a_stage_takes_the_place_of_one_that_was_not_done() {
    let app = App::staged();
    // It is killed at every step of it: one of the two is done, and never a mix of them.
    for step in 0.. {
        let app = app.copy();
        app.disk.restart_and_kill_at(step);
        let _ = Swap::new(&app.disk, &dirs()).stage(&restore(third()), &|| true);
        let killed = app.disk.was_killed();
        for is_lost in [false, true] {
            let app = app.copy();
            app.disk.lose(|_| is_lost);
            app.start();
            let now = app.files();
            assert!(
                now == third() || killed && (now == old() || now == new()),
                "at {step}"
            );
        }
        if !killed {
            break;
        }
    }
}

type Loss = Box<dyn Fn(usize) -> bool>;

/// How the power can go: not at all, with all that was not synced, and with what was not in each folder
/// alone.
fn losses(disk: &Mem) -> Vec<Loss> {
    let unsynced = disk.unsynced();
    let mut losses: Vec<Loss> = vec![Box::new(|_| false)];
    if unsynced.len() > 1 {
        losses.push(Box::new(|_| true));
    }
    for one in unsynced {
        losses.push(Box::new(move |at| at == one));
    }
    losses
}

/// Kills the next start of `app` at every step, and the one after it at every step too, with the power
/// gone in each way, and has `check` look at what the one after that leaves.
fn killed_everywhere(app: &App, states: &[&Files], check: &dyn Fn(&App, Option<Applied>)) {
    let all_there = |app: &App, when: &str| {
        for state in states {
            assert!(app.has(state), "a state is lost: {when}");
        }
    };
    for first in 0.. {
        let once = app.copy();
        once.disk.restart_and_kill_at(first);
        once.go_on();
        let first_was_killed = once.disk.was_killed();
        for is_lost in losses(&once.disk) {
            let once = once.copy();
            once.disk.lose(is_lost);
            all_there(&once, &format!("{first}"));
            for second in 0.. {
                let twice = once.copy();
                twice.disk.restart_and_kill_at(second);
                twice.go_on();
                let was_killed = twice.disk.was_killed();
                for is_lost in [false, true] {
                    let twice = twice.copy();
                    twice.disk.lose(|_| is_lost);
                    all_there(&twice, &format!("{first}, {second}"));
                    let applied = twice.start();
                    assert!(!twice.is_planned(), "{first}, {second}");
                    all_there(&twice, &format!("{first}, {second}, and a start"));
                    check(&twice, applied);
                    assert_eq!(twice.start(), None, "{first}, {second}");
                }
                if !was_killed {
                    break;
                }
            }
        }
        if !first_was_killed {
            assert!(first > 15, "there were steps");
            break;
        }
    }
}

#[test]
fn killed_after_any_step_the_next_start_finishes() {
    let (old, new) = (old(), new());
    killed_everywhere(&App::staged(), &[&old, &new], &|app, _| {
        // No window came with the new ones when the start that had them was killed at its end: then it
        // is the old ones again, and the new ones are kept.
        let other = if app.files() == new { &old } else { &new };
        assert!(app.files() == new || app.files() == old);
        assert!(app.earlier().iter().any(|(_, earlier)| earlier == other));
        assert!(app.earlier().len() <= 2);
    });
}

#[test]
fn killed_on_the_way_back_nothing_is_lost_either() {
    let (old, new) = (old(), new());
    let [by_itself, wanted] = going_back();
    killed_everywhere(&by_itself, &[&old, &new], &|app, _| {
        assert_eq!(app.files(), old);
        assert!(app.earlier().iter().any(|(_, earlier)| *earlier == new));
    });
    killed_everywhere(&wanted, &[&old, &new], &|app, _| {
        assert!(app.files() == new || app.files() == old);
    });
}

/// An app that goes back to [`old`] from [`new`]: by itself, and because the user wants it.
fn going_back() -> [App; 2] {
    let by_itself = App::staged();
    by_itself.start_unshown();
    let wanted = App::staged();
    wanted.start();
    let undo = Next {
        why: Why::Undo,
        files: wanted.read_before(1),
        took: Some(1),
    };
    assert!(wanted.stage(&undo));
    [by_itself, wanted]
}

/// A start that goes on where another was killed can fail, and then gives up what is nearly done.
#[test]
fn killed_and_then_failing_nothing_is_lost() {
    let [back, wanted] = going_back();
    for (app, by_itself, is_back) in [
        (App::staged(), false, false),
        (back, true, true),
        (wanted, false, true),
    ] {
        // A restore that is given up is in the user's file as before. A state to go back to is here alone.
        let all_there = |app: &App| app.has(&old()) && (!is_back || app.has(&new()));
        for first in 0.. {
            let once = app.copy();
            once.disk.restart_and_kill_at(first);
            once.go_on();
            let was_killed = once.disk.was_killed();
            for second in 0.. {
                let twice = once.copy();
                twice
                    .disk
                    .restart_with(Rc::new(move |at, _, _| at == second));
                twice.go_on();
                let asked = twice.disk.asked();
                let when = format!("{first}, {second}");
                assert!(all_there(&twice), "{when}");
                if by_itself {
                    // Without a window, the starts after it get to the files that had one.
                    let unshown = twice.copy();
                    while unshown.start_unshown().is_some() {}
                    assert_eq!(unshown.files(), old(), "{when}");
                    assert!(unshown.has(&new()), "{when}");
                }
                twice.start();
                assert!(all_there(&twice), "{when}");
                assert!(twice.files() == old() || twice.files() == new(), "{when}");
                if asked <= second {
                    break;
                }
            }
            if !was_killed {
                break;
            }
        }
    }
}

#[test]
fn killed_with_three_kept_only_the_oldest_goes() {
    let app = App::with(&old());
    for text in ["a", "b", "c"] {
        assert!(app.stage(&restore(vec![(Kept::Settings, Some(text.into()))])));
        app.start();
    }
    assert!(app.stage(&restore(vec![(Kept::Settings, Some(b"d".to_vec()))])));
    let state = |text: &str| vec![(Kept::Settings, Some(text.as_bytes().to_vec()))];
    killed_everywhere(&app, &[], &|app, _| {
        let now = app.files()[0].1.clone().expect("settings");
        let earlier: Vec<Files> = app.earlier().into_iter().map(|(_, files)| files).collect();
        // One more for each time that it was killed before the oldest could go.
        assert!(earlier.len() <= MOST_BEFORE + 2);
        assert!(earlier.contains(&state("b")) || earlier.contains(&state("d")));
        assert!(now == b"c" || earlier.contains(&state("c")));
        assert!(now == b"d" || earlier.contains(&state("d")));
    });
}

/// What has to be true after a start at which something failed, and what the app may do then.
fn check_failed(app: &App, applied: Option<Applied>, when: &str) {
    match applied {
        Some(Applied::Done(_)) => assert!(app.files() == new() && app.has(&old()), "{when}"),
        Some(Applied::Failed(_)) => {
            assert_eq!(app.files(), old(), "{when}");
            assert!(!app.is_planned(), "{when}");
        }
        Some(Applied::Half(_)) => assert!(app.has(&old()) && app.has(&new()), "{when}"),
        // The app would save its files after that, and the next start put others over them.
        None => panic!("a plan waits, and it says there is nothing to do: {when}"),
    }
    if matches!(applied, Some(Applied::Half(_))) {
        // The disk is well again at the next start.
        let applied = app.start();
        assert!(
            matches!(applied, Some(Applied::Done(_))),
            "{applied:?} {when}"
        );
        assert!(app.files() == new() && app.has(&old()), "{when}");
    } else {
        // A window comes, the user changes something, and that stays.
        app.disk.restart();
        Swap::new(&app.disk, &dirs()).shown().expect("shown");
        app.write(&third());
        assert_eq!(app.start(), None, "{when}");
        assert_eq!(app.files(), third(), "{when}");
        if matches!(applied, Some(Applied::Done(_))) {
            assert!(app.has(&old()), "{when}");
        }
    }
}

/// Starts an app that has a swap to do on a disk that fails as `fails` says: how often it was asked.
fn failing(fails: Fails, when: &str) -> usize {
    let app = App::staged();
    app.disk.restart_with(fails);
    let applied = app.go_on();
    let asked = app.disk.asked();
    check_failed(&app, applied, when);
    asked
}

#[test]
fn whatever_fails_once_or_twice_the_files_are_whole_or_it_goes_on() {
    for first in 0.. {
        let asked = failing(Rc::new(move |at, _, _| at == first), &format!("{first}"));
        if asked <= first {
            assert!(first > 40, "there were steps");
            break;
        }
        for second in first + 1..asked {
            failing(
                Rc::new(move |at, _, _| at == first || at == second),
                &format!("{first}, {second}"),
            );
        }
    }
}

#[test]
fn a_disk_that_stops_working_loses_nothing() {
    for first in 0.. {
        let asked = failing(Rc::new(move |at, _, _| at >= first), &format!("{first}"));
        if asked <= first {
            break;
        }
    }
}

#[test]
fn a_full_disk_leaves_the_files_as_they_were() {
    for first in 0.. {
        let app = App::staged();
        app.disk.restart_with(Rc::new(move |at, op, _| {
            at >= first && matches!(op, Op::Put | Op::Make)
        }));
        let applied = app.go_on();
        if app.disk.asked() <= first {
            break;
        }
        check_failed(&app, applied, &format!("{first}"));
    }
    // Full from the start on, not one file is changed, and the swap is given up.
    let app = App::staged();
    app.disk.restart_with(Rc::new(|_, op, _| op == Op::Put));
    assert_eq!(
        app.go_on(),
        Some(Applied::Failed(io::ErrorKind::StorageFull))
    );
    assert!(app.files() == old() && app.kept_names().is_empty());
}

#[test]
fn a_file_held_open_by_another_program_changes_nothing() {
    let (old_files, new_files) = (old(), new());
    let paths: Vec<PathBuf> = {
        let dirs = dirs();
        let swap = Swap::new(&READER, &dirs);
        let places = Kept::ALL.map(|file| swap.place(file)).into_iter();
        let staged = Kept::ALL.map(|file| swap.next.join(file.file_name()));
        let saved = Kept::ALL.map(|file| swap.making.join(file.file_name()));
        let own = [
            swap.restore.clone(),
            swap.next.clone(),
            swap.next.join(PLAN),
            swap.next.join(SAVED),
            swap.making.clone(),
            swap.making.join(LIST),
            swap.trial.clone(),
            swap.before(1),
            swap.before(1).join(LIST),
        ];
        places.chain(staged).chain(saved).chain(own).collect()
    };
    let may_read: [fn(Op) -> bool; 2] =
        [|op| !matches!(op, Op::What | Op::Read), |op| op != Op::What];
    for path in paths {
        for holds in may_read {
            let app = App::staged();
            let held = path.clone();
            let fails: Fails = Rc::new(move |_, op, at| at == held && holds(op));
            app.disk.restart_with(Rc::clone(&fails));
            let applied = app.go_on();
            // And again at the next start, when it is still held.
            if matches!(applied, Some(Applied::Half(_))) {
                assert!(app.has(&old_files) && app.has(&new_files));
                app.disk.restart_with(Rc::clone(&fails));
                let again = app.go_on();
                check_failed(&app, again, "held twice");
            } else {
                check_failed(&app, applied, "held");
            }
        }
    }
}

/// Settings on a server that does not answer for a moment look as if there were none.
#[test]
fn a_folder_that_is_away_for_a_moment_is_not_taken_for_empty() {
    let [back, wanted] = going_back();
    for (app, is_back) in [(App::staged(), false), (back, true), (wanted, true)] {
        for first in 0.. {
            let mut asked = 0;
            for steps in 1..16 {
                let app = app.copy();
                app.disk
                    .restart_without(Path::new("config"), first..first + steps);
                let applied = app.go_on();
                asked = app.disk.asked();
                let when = format!("{first}, for {steps}: {applied:?}");
                assert!(app.has(&old()) && (!is_back || app.has(&new())), "{when}");
                match applied {
                    _ if !is_back => check_failed(&app, applied, &when),
                    Some(Applied::Done(_)) => assert_eq!(app.files(), old(), "{when}"),
                    Some(Applied::Failed(_)) => assert_eq!(app.files(), new(), "{when}"),
                    Some(Applied::Half(_)) => {
                        app.start();
                        assert_eq!(app.files(), old(), "{when}");
                    }
                    None => panic!("a plan waits: {when}"),
                }
            }
            if asked <= first {
                assert!(first > 15, "there were steps");
                break;
            }
        }
    }
}

/// `app` after a start that was killed, as soon as `is_then` says.
fn killed_when(app: &App, is_then: impl Fn(&App) -> bool) -> App {
    let killed = (0..).find_map(|step| {
        let app = app.copy();
        app.disk.restart_and_kill_at(step);
        app.go_on();
        assert!(app.disk.was_killed(), "it was never so");
        is_then(&app).then_some(app)
    });
    killed.expect("one of them")
}

#[test]
fn a_start_that_cannot_look_says_that_the_files_may_be_half() {
    let app = killed_when(&App::staged(), |app| app.files() != old());
    assert!(app.files() != new(), "it is half of each");
    app.disk.restart_with(Rc::new(|at, _, _| at == 0));
    assert_eq!(app.go_on(), Some(Applied::Half(io::ErrorKind::StorageFull)));
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    assert!(app.files() == new() && app.has(&old()));
}

#[test]
fn a_file_that_another_wrote_since_is_not_removed() {
    let saved = Path::new("data").join(RESTORE).join(NEXT).join(SAVED);
    let app = killed_when(&App::staged(), |app| {
        app.disk.file(&saved).is_some() && !app.befores().is_empty()
    });
    assert_eq!(app.files(), old());
    // There was no list as the old files were kept, and the one that is there now is not that of the plan.
    let list = vec![(Kept::Collections, Some(b"another list".to_vec()))];
    app.write(&list);
    let settings = Path::new("config").join(Kept::Settings.file_name());
    app.disk
        .restart_with(Rc::new(move |_, op, at| op == Op::Put && at == settings));
    assert_eq!(
        app.go_on(),
        Some(Applied::Failed(io::ErrorKind::StorageFull))
    );
    let mut with_it = old();
    with_it[1].1.clone_from(&list[0].1);
    assert_eq!(app.files(), with_it);
}

#[test]
fn a_disk_that_fails_both_ways_is_half_and_goes_on_at_the_next_start() {
    let app = App::staged();
    let (list, place) = {
        let dirs = dirs();
        let swap = Swap::new(&READER, &dirs);
        (swap.place(Kept::Collections), swap.place(Kept::Settings))
    };
    // The settings are in, the list is not, and then the settings cannot be put back.
    let puts = std::cell::Cell::new(0);
    app.disk.restart_with(Rc::new(move |_, op, at| {
        op == Op::Put && (at == list || at == place && puts.replace(puts.get() + 1) > 0)
    }));
    assert_eq!(app.go_on(), Some(Applied::Half(io::ErrorKind::StorageFull)));
    assert!(app.files() != old() && app.files() != new());
    assert!(app.has(&old()) && app.has(&new()));
    // No other swap is begun over it, and looking at it does no harm.
    app.disk.restart();
    let staged = Swap::new(&app.disk, &dirs()).stage(&restore(third()), &|| true);
    assert_eq!(
        staged.expect_err("refused").kind(),
        io::ErrorKind::ResourceBusy
    );
    Swap::new(&app.disk, &dirs()).shown().expect("shown");
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    assert_eq!(app.files(), new());
    assert_eq!(app.earlier(), [(1, old())]);
}

#[test]
fn a_restore_that_never_showed_a_window_is_taken_back() {
    let app = App::staged();
    assert_eq!(app.start_unshown(), Some(Applied::Done(Why::Restore)));
    assert_eq!(app.files(), new());
    assert_eq!(app.start_unshown(), Some(Applied::Done(Why::Back)));
    assert_eq!(app.files(), old());
    // Once: it does not go to and fro.
    assert_eq!(app.start_unshown(), None);
    assert_eq!(app.files(), old());
}

#[test]
fn taken_back_it_is_kept_too() {
    let app = App::staged();
    app.start_unshown();
    app.start_unshown();
    let befores = app.befores();
    assert_eq!(befores.len(), 1);
    assert_eq!((befores[0].n, befores[0].why), (2, Why::Back));
    assert_eq!(app.read_before(2), new());
}

#[test]
fn a_way_back_that_fails_is_tried_again() {
    let steps = {
        let app = App::staged();
        app.start_unshown();
        app.start_unshown();
        app.disk.asked()
    };
    for step in 0..steps {
        let app = App::staged();
        app.start_unshown();
        app.disk.restart_with(Rc::new(move |at, _, _| at == step));
        let applied = app.go_on();
        assert!(app.has(&old()) && app.has(&new()), "at {step}");
        match applied {
            Some(Applied::Done(why)) => assert!(why == Why::Back && app.files() == old()),
            Some(Applied::Failed(_)) | None => assert!(app.files() == new(), "at {step}"),
            Some(Applied::Half(_)) => {}
        }
        // Still no window came.
        app.start_unshown();
        assert_eq!(app.files(), old(), "at {step}");
        assert!(app.has(&new()), "at {step}");
        assert_eq!(app.start_unshown(), None, "at {step}");
    }
}

#[test]
fn a_way_back_on_a_full_disk_is_given_up_and_tried_again() {
    let [by_itself, _] = going_back();
    // It fills up when the way back is staged.
    let app = killed_when(&by_itself, App::is_planned);
    app.disk.restart_with(Rc::new(|_, op, _| op == Op::Put));
    // The mark that no window came is there already, so that it is no half swap.
    assert_eq!(
        app.go_on(),
        Some(Applied::Failed(io::ErrorKind::StorageFull))
    );
    assert!(app.files() == new() && !app.is_planned());
    assert_eq!(app.start_unshown(), Some(Applied::Done(Why::Back)));
    assert!(app.files() == old() && app.has(&new()));
}

#[test]
fn two_restores_in_a_row_leave_the_first_state() {
    let app = App::staged();
    app.start();
    assert!(app.stage(&restore(third())));
    assert_eq!(app.start(), Some(Applied::Done(Why::Restore)));
    assert_eq!(app.files(), third());
    assert_eq!(app.earlier(), [(2, new()), (1, old())]);
}

/// Goes back to the earlier state `n`.
fn undo(app: &App, n: u32) {
    let next = Next {
        why: Why::Undo,
        files: app.read_before(n),
        took: Some(n),
    };
    assert!(app.stage(&next));
    assert_eq!(app.start(), Some(Applied::Done(Why::Undo)));
}

#[test]
fn going_back_twice_is_where_it_began() {
    let app = App::staged();
    app.start();
    undo(&app, 1);
    assert_eq!(app.files(), old());
    assert_eq!(app.earlier(), [(2, new())]);
    undo(&app, 2);
    assert_eq!(app.files(), new());
    assert_eq!(app.earlier(), [(3, old())]);
}

#[test]
fn going_to_and_fro_pushes_nothing_out() {
    let app = App::with(&old());
    for next in [new(), third(), new()] {
        assert!(app.stage(&restore(next)));
        app.start();
    }
    for _ in 0..10 {
        let newest = app.befores()[0].n;
        undo(&app, newest);
        let earlier = app.earlier();
        assert_eq!(earlier.len(), 3);
        assert!(earlier[2] == (1, old()) && earlier[1] == (2, new()));
    }
    assert_eq!(app.files(), new());
}

#[test]
fn going_back_leaves_the_files_not_changed() {
    let app = App::with(&old());
    assert!(app.stage(&restore(vec![(Kept::Settings, Some(b"new".to_vec()))])));
    app.start();
    // The user goes on with the labels.
    let worn = vec![(Kept::Labels, Some(b"newer labels".to_vec()))];
    app.write(&worn);
    undo(&app, 1);
    let mut all = old();
    all[3].1.clone_from(&worn[0].1);
    assert_eq!(app.files(), all);
}

#[test]
fn three_are_kept() {
    let app = App::with(&old());
    for text in ["a", "b", "c", "d", "e"] {
        assert!(app.stage(&restore(vec![(Kept::Settings, Some(text.into()))])));
        app.start();
    }
    let numbers: Vec<u32> = app.befores().iter().map(|before| before.n).collect();
    assert_eq!(numbers, [5, 4, 3]);
    assert_eq!(app.read_before(3), [(Kept::Settings, Some(b"b".to_vec()))]);
    assert_eq!(app.kept_names(), ["before-3", "before-4", "before-5"]);
}

#[test]
fn a_state_that_is_not_whole_is_none() {
    let app = App::staged();
    app.start();
    let restore_dir = Path::new("data").join(RESTORE);
    // What is left of one that was removed, one that a later version wrote, and other names.
    for (name, list) in [
        ("before-7", None),
        (
            "before-5",
            Some(&br#"{"why":"wish","at":1,"files":[]}"#[..]),
        ),
        ("before-x", Some(br#"{"why":"undo","at":1,"files":[]}"#)),
        ("before-03", Some(br#"{"why":"undo","at":1,"files":[]}"#)),
    ] {
        let folder = restore_dir.join(name);
        app.disk.make(&folder).expect("made");
        app.disk.write(&folder.join("settings.toml"), Some(b"x"));
        app.disk.write(&folder.join(LIST), list);
    }
    let link = restore_dir.join("before-6");
    app.disk.link(&link);
    assert_eq!(app.earlier(), [(1, old())]);
    // The next one gets a number of its own, and the rubbish goes.
    assert!(app.stage(&restore(third())));
    app.start();
    assert_eq!(app.earlier(), [(8, new()), (1, old())]);
    let names = app.kept_names();
    assert!(!names.contains(&"before-7".to_owned()) && !names.contains(&"before-6".to_owned()));
    assert!(names.contains(&"before-5".to_owned()));
}

#[test]
fn a_plan_that_cannot_be_read_changes_nothing() {
    for junk in [
        &b""[..],
        b"{",
        b"\0\0\0\0",
        br#"{"why":"restore"}"#,
        br#"{"why":"restore","files":[{"file":"connections","there":true}]}"#,
    ] {
        let app = App::staged();
        let plan = Path::new("data").join(RESTORE).join(NEXT).join(PLAN);
        app.disk.write(&plan, Some(junk));
        let applied = app.start();
        assert_eq!(applied, Some(Applied::Failed(io::ErrorKind::InvalidData)));
        assert!(app.files() == old() && app.kept_names().is_empty());
        assert_eq!(app.start(), None);
    }
    // Where the files were half changed for it, the old ones come back.
    let half_done = (0..).find_map(|step| {
        let app = App::staged();
        app.disk.restart_and_kill_at(step);
        app.go_on();
        (app.files() != old()).then_some(app)
    });
    let app = half_done.expect("one that was killed then");
    assert!(app.files() != new(), "it is half of each");
    let plan = Path::new("data").join(RESTORE).join(NEXT).join(PLAN);
    app.disk.write(&plan, Some(b"{"));
    assert_eq!(app.start(), Some(Applied::Done(Why::Back)));
    assert_eq!(app.files(), old());
}

#[test]
fn a_new_file_that_is_gone_changes_nothing() {
    let app = App::staged();
    let gone = Path::new("data")
        .join(RESTORE)
        .join(NEXT)
        .join("collections.toml");
    app.disk.write(&gone, None);
    assert_eq!(app.start(), Some(Applied::Failed(io::ErrorKind::NotFound)));
    assert_eq!(app.files(), old());
    assert_eq!(app.befores(), [] as [Before; 0]);
}

#[test]
fn a_trial_of_nothing_is_forgotten() {
    let app = App::staged();
    app.start();
    let trial = Path::new("data").join(RESTORE).join(TRIAL);
    for junk in [&b"7"[..], b"", b"x", b"01", b"99999999999", b"\xFF"] {
        app.disk.write(&trial, Some(junk));
        assert_eq!(app.start_unshown(), None);
        assert!(app.disk.file(&trial).is_none() && app.files() == new());
    }
}

#[test]
fn a_link_in_place_of_the_folder_is_not_followed() {
    let app = App::with(&old());
    let link = Path::new("data").join(RESTORE);
    app.disk.link(&link);
    app.disk.restart();
    assert_eq!(app.go_on(), None);
    let dirs = dirs();
    let swap = Swap::new(&app.disk, &dirs);
    assert!(swap.stage(&restore(new()), &|| true).is_err());
    assert_eq!(swap.befores(), [] as [Before; 0]);
    swap.shown().expect("nothing to do");
    assert_eq!(swap.disk.what(&link).expect("asked"), Some(Is::Other));
    assert_eq!(app.files(), old());
}

#[cfg(unix)]
#[test]
fn a_real_link_is_not_followed() {
    let (dir, config, data) = on_disk();
    let dirs = Dirs {
        config: &config,
        data: &data,
    };
    assert!(stage(&dirs, &restore(new()), &|| true, &put).expect("staged"));
    let elsewhere = dir.path().join("elsewhere");
    fs::rename(data.join(RESTORE), &elsewhere).expect("moved");
    std::os::unix::fs::symlink(&elsewhere, data.join(RESTORE)).expect("linked");
    assert_eq!(apply(&dirs, NOW, &put), None);
    assert!(stage(&dirs, &restore(new()), &|| true, &put).is_err());
    assert_eq!(befores(&dirs), [] as [Before; 0]);
    assert!(
        elsewhere.join(NEXT).join(PLAN).exists(),
        "nothing is touched"
    );
    assert_eq!(read_all(&dirs), old());
    // Nor is one in the folder: it goes, and what it leads to stays.
    fs::remove_file(data.join(RESTORE)).expect("removed");
    fs::create_dir(data.join(RESTORE)).expect("made");
    std::os::unix::fs::symlink(elsewhere.join(NEXT), data.join(RESTORE).join(NEXT))
        .expect("linked");
    assert_eq!(apply(&dirs, NOW, &put), None);
    assert!(!data.join(RESTORE).join(NEXT).exists());
    assert!(elsewhere.join(NEXT).join(PLAN).exists());
}

/// The next of a row of numbers that is the same every time.
fn next_of(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    usize::try_from(*seed >> 33).expect("31 bits")
}

/// A long life of an app: swaps, ways back and changes of the user's in any order, with starts that are
/// killed, lose power, fail anywhere or do not reach the settings for a while. The state the user had last is never lost.
#[test]
fn a_long_life_loses_no_state() {
    let mut seed = 0x2545_F491_4F6C_DD1D;
    for life in 0..300 {
        let app = App::with(&old());
        // What the user saw last, all of it in the files.
        let mut state = old();
        // And what the user wants to go back to.
        let mut wanted = old();
        // What happened, for the one who has to find out why.
        let mut past = vec![format!("life {life}")];
        for turn in 0..12 {
            let text = format!("{turn}");
            let files = files([Some(&text), None, Some(&text), Some(&text), None]);
            if next_of(&mut seed).is_multiple_of(3) {
                past.push("the user writes".to_owned());
                app.write(&files);
                state.clone_from(&files);
                wanted = files;
            } else {
                let earlier = app.earlier();
                let next = match earlier.get(next_of(&mut seed) % 4) {
                    Some((n, files)) => Next {
                        why: Why::Undo,
                        files: files.clone(),
                        took: Some(*n),
                    },
                    None => restore(files),
                };
                past.push(format!("{next:?}"));
                assert!(app.stage(&next), "{past:#?}");
                if next.why == Why::Undo {
                    wanted = next.files;
                }
            }
            for _ in 0..next_of(&mut seed) % 4 {
                let at = next_of(&mut seed) % 90;
                let (how, fails): (_, Fails) = match next_of(&mut seed) % 4 {
                    0 => ("killed", Rc::new(|_, _, _| false)),
                    3 => ("away", Rc::new(|_, _, _| false)),
                    // What is not synced because that failed is no matter unless the power goes too.
                    1 => (
                        "failing once",
                        Rc::new(move |step, op, _| step == at && op != Op::Sync),
                    ),
                    _ => (
                        "full",
                        Rc::new(move |step, op, _| step >= at && op == Op::Put),
                    ),
                };
                if how == "killed" {
                    app.disk.restart_and_kill_at(at);
                } else if how == "away" {
                    let until = at + 1 + next_of(&mut seed) % 20;
                    app.disk.restart_without(Path::new("config"), at..until);
                } else {
                    app.disk.restart_with(fails);
                }
                let applied = app.go_on();
                let lost = next_of(&mut seed);
                // Nor was anything synced in a folder that is away.
                let loses = how != "away";
                app.disk
                    .lose(|folder| loses && lost >> (folder % 31) & 1 == 1);
                let names = app.kept_names();
                past.push(format!("{how} at {at}: {applied:?}, {names:?}"));
                assert!(app.has(&state) && app.has(&wanted), "{past:#?}");
            }
            let applied = app.start();
            past.push(format!("{applied:?}, {:?}", app.kept_names()));
            assert!(!app.is_planned(), "{past:#?}");
            assert!(app.has(&state) && app.has(&wanted), "{past:#?}");
            if matches!(applied, Some(Applied::Done(_))) {
                assert!(app.befores().len() <= MOST_BEFORE, "{past:#?}");
            }
            // All of it is of one state.
            let now = app.files();
            assert!(now[0].1 == now[2].1 || now == old(), "{past:#?}");
            state.clone_from(&now);
            wanted = now;
        }
    }
}

#[test]
fn debug_shows_no_content_and_no_path() {
    let shown = format!("{:?} {:?}", restore(old()), dirs());
    assert!(shown.contains("Restore") && shown.contains("Theme"));
    assert!(
        !shown.contains("config") && !shown.contains("111, 108, 100"),
        "{shown}"
    );
}
