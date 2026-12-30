//! The window that compares two folders (SYNC-01 to SYNC-04), with folders of a disk that are really
//! compared.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, SystemTime};

use rf_sync::{Act, Ask};
use rf_vfs::{CancelToken, NameFolding, Vfs};
use tempfile::TempDir;

use super::*;
use crate::keys::CompareKey as Key;

/// Two folders of a temporary one.
struct Two {
    dir: TempDir,
    trash: [bool; 2],
}

impl Two {
    /// `files` are ways from the folder, each written with the seconds of its time: `l:` and `r:` before
    /// it say which folder has it, and nothing says both.
    fn new(files: &[(&str, u64)]) -> Two {
        let dir = tempfile::tempdir().expect("a temporary folder");
        for side in ["left", "right"] {
            fs::create_dir(dir.path().join(side)).expect("a folder");
        }
        let two = Two {
            dir,
            trash: [true; 2],
        };
        for (way, secs) in files {
            match way.split_once(':') {
                Some(("l", way)) => two.write("left", way, *secs),
                Some(("r", way)) => two.write("right", way, *secs),
                _ => {
                    two.write("left", way, *secs);
                    two.write("right", way, *secs);
                }
            }
        }
        two
    }

    fn write(&self, side: &str, way: &str, secs: u64) {
        let path = self.dir.path().join(side).join(way);
        fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        let file = File::create(&path).expect("a file");
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        file.set_modified(at).expect("its time");
    }

    fn at(&self, way: &str) -> VPath {
        VPath::local(self.dir.path().join(Path::new(way))).expect("a path")
    }

    /// The window, with the folders compared.
    fn window(&self) -> Comparing {
        let (mut window, effects) = Comparing::new(self.at("left"), self.at("right"));
        self.compare(&mut window, &effects);
        window
    }

    /// Does the comparison that `effects` ask for.
    fn compare(&self, window: &mut Comparing, effects: &[CompareEffect]) {
        let [CompareEffect::Compare(request)] = effects else {
            panic!("a comparison, not {effects:?}");
        };
        let ask = Ask {
            left: request.left.clone(),
            right: request.right.clone(),
            folding: NameFolding::Exact,
            content: request.content,
        };
        let compared = rf_sync::compare(&ask, &Vfs::with_local(), &CancelToken::new(), &|_| ());
        window.told(compared.map(|compared| Table::new(compared, request.mode, self.trash)));
    }
}

/// The lines of the table, each as `  name kind act`: `+` before the name of a folder that is folded, `-` of
/// one that is not, `*` after a row that is picked, `<` after the one the keys are on, and `!` after what the
/// user chose.
fn picture(window: &Comparing) -> Vec<String> {
    let table = window.table().expect("a table");
    let lines = (0..table.len()).map(|line| {
        let line = table.line(line).expect("a line");
        let fold = match (line.can_fold, line.folded) {
            (true, true) => "+",
            (true, false) => "-",
            _ => "",
        };
        let act = match line.act {
            Act::ToRight => " >>",
            Act::ToLeft => " <<",
            Act::DeleteLeft | Act::DeleteRight => " del",
            Act::Choose => " ?",
            Act::Leave => "",
        };
        let mark = |on: bool, mark: &'static str| if on { mark } else { "" };
        let kind = if line.shared {
            String::new()
        } else {
            format!(" {:?}", line.kind)
        };
        format!(
            "{}{fold}{}{kind}{act}{}{}{}",
            "  ".repeat(usize::from(line.row.depth)),
            line.row.name.to_string_lossy(),
            mark(line.by_hand, "!"),
            mark(line.picked, "*"),
            mark(line.current, "<"),
        )
    });
    lines.collect()
}

/// Presses `keys` one after another, none of which asks anything of others.
fn press(window: &mut Comparing, keys: &[Key]) {
    for key in keys {
        let effects = window.key(*key, 3);
        assert!(effects.is_empty(), "{key:?}: {effects:?}");
    }
}

const DOWN: Key = Key::Move(Way::Down, false);
const UP: Key = Key::Move(Way::Up, false);

#[test]
fn what_is_alike_shows_only_when_it_is_asked_for() {
    let two = Two::new(&[
        ("same", 1),
        ("in/same", 1),
        ("in/l", 1),
        ("l:new", 1),
        ("l:changed", 9),
        ("r:changed", 1),
        ("other/same", 1),
        ("r:other/deep/new", 1),
    ]);
    let mut window = two.window();
    // A folder shows for what is in it; one that a side alone has is folded.
    assert_eq!(
        picture(&window),
        [
            "-other",
            "  +deep OnlyRight",
            "changed LeftNewer >>",
            "new OnlyLeft >>",
        ]
    );
    window.show(Kind::Same, true);
    window.show(Kind::OnlyRight, false);
    assert_eq!(
        picture(&window),
        [
            "-in",
            "  l Same",
            "  same Same",
            "-other",
            "  same Same",
            "changed LeftNewer >>",
            "new OnlyLeft >>",
            "same Same",
        ]
    );
}

#[test]
fn the_keys_go_from_line_to_line_and_in_and_out_of_folders() {
    let two = Two::new(&[
        ("l:a/b/1", 1),
        ("l:a/b/2", 1),
        ("same/x", 1),
        ("l:same/y", 1),
        ("l:z", 1),
    ]);
    let mut window = two.window();
    press(&mut window, &[DOWN, Key::Unfold, Key::Unfold]);
    assert_eq!(
        picture(&window),
        [
            "-a OnlyLeft >>",
            "  +b OnlyLeft >>*<",
            "-same",
            "  y OnlyLeft >>",
            "z OnlyLeft >>",
        ]
    );
    // Out of the folder, which then folds, with the keys on it.
    press(&mut window, &[Key::Fold, Key::Fold]);
    assert_eq!(
        picture(&window),
        [
            "+a OnlyLeft >>*<",
            "-same",
            "  y OnlyLeft >>",
            "z OnlyLeft >>"
        ]
    );
    // What is folded away takes the keys to the folder it is in.
    press(&mut window, &[Key::Move(Way::Bottom, false), UP]);
    window.fold(1);
    assert_eq!(
        picture(&window),
        ["+a OnlyLeft >>", "+same*<", "z OnlyLeft >>"]
    );
    // With Shift every line on the way is picked, from where it began.
    press(&mut window, &[Key::Move(Way::PageDown, true)]);
    assert_eq!(
        picture(&window),
        ["+a OnlyLeft >>", "+same*", "z OnlyLeft >>*<"]
    );
    press(&mut window, &[Key::Move(Way::Top, true)]);
    assert_eq!(
        picture(&window),
        ["+a OnlyLeft >>*<", "+same*", "z OnlyLeft >>"]
    );
    window.click(2, true, false);
    window.click(1, true, false);
    assert_eq!(
        picture(&window),
        ["+a OnlyLeft >>*", "+same<", "z OnlyLeft >>*"]
    );
}

#[test]
fn a_choice_is_for_what_is_picked_and_never_for_what_does_not_show() {
    let two = Two::new(&[
        ("l:in/new", 1),
        ("r:in/old", 1),
        ("l:in/changed", 9),
        ("r:in/changed", 1),
        ("in/same", 1),
        ("r:there", 1),
    ]);
    let mut window = two.window();
    window.show(Kind::LeftNewer, false);
    assert_eq!(
        picture(&window),
        [
            "-in",
            "  new OnlyLeft >>",
            "  old OnlyRight",
            "there OnlyRight"
        ]
    );
    assert_eq!(window.offers(), Offers::default());
    // Of a folder it is what is in it that is chosen for, where it can be.
    window.click(0, false, false);
    let all = Offers {
        to_right: true,
        to_left: true,
        delete: true,
    };
    assert_eq!(window.offers(), all);
    press(&mut window, &[Key::Delete]);
    assert_eq!(
        picture(&window),
        [
            "-in*<",
            "  new OnlyLeft del!",
            "  old OnlyRight del!",
            "there OnlyRight",
        ]
    );
    // The changed file, which does not show, goes by the way chosen still.
    assert_eq!(window.sums().to_right.files, 1);
    // Space leaves it all, and again it goes by the way chosen.
    press(&mut window, &[Key::Skip]);
    assert_eq!(window.sums().deletes(), 0);
    press(&mut window, &[Key::Skip]);
    assert_eq!(
        picture(&window),
        [
            "-in*<",
            "  new OnlyLeft >>",
            "  old OnlyRight",
            "there OnlyRight"
        ]
    );
    // What cannot be done is said.
    press(&mut window, &[Key::Move(Way::Bottom, false), Key::ToRight]);
    assert_eq!(window.note(), Some(Note::NotPossible));
    window.note_seen();
    press(&mut window, &[Key::ToLeft]);
    assert_eq!((window.note(), window.sums().to_left.files), (None, 1));
}

#[test]
fn another_way_to_sync_takes_what_was_chosen_by_hand_with_it() {
    let two = Two::new(&[("l:a", 1), ("l:b", 1), ("r:c", 1)]);
    let mut window = two.window();
    window.go_by(Mode::Mirror);
    assert_eq!(
        picture(&window),
        ["a OnlyLeft >>", "b OnlyLeft >>", "c OnlyRight del"]
    );
    assert_eq!(window.note(), None);
    press(&mut window, &[Key::PickAll, Key::Skip]);
    window.go_by(Mode::Both);
    assert_eq!(window.note(), Some(Note::ChoicesGone(3)));
    assert_eq!(
        picture(&window),
        ["a OnlyLeft >>*<", "b OnlyLeft >>*", "c OnlyRight <<*"]
    );
}

/// The one thing `effects` ask for is to put the job together.
fn puts_together(effects: &[CompareEffect]) -> bool {
    matches!(effects, [CompareEffect::Work { .. }])
}

#[test]
fn nothing_is_asked_before_a_copy_and_much_before_a_loss() {
    let files = [
        ("same", 1),
        ("l:a", 1),
        ("r:b", 1),
        ("r:c", 1),
        ("l:d", 9),
        ("r:d", 1),
    ];
    let mut two = Two::new(&files);
    let mut window = two.window();
    assert!(puts_together(&window.sync()));

    let mut window = two.window();
    window.go_by(Mode::Mirror);
    assert!(window.sync().is_empty());
    let asked = Question {
        deletes: [0, 2],
        ..Question::default()
    };
    assert_eq!(window.question(), Some(&asked));
    assert!(!asked.is_grave());
    // Nothing goes on behind the question; no is no.
    assert!(window.key(Key::Sync, 3).is_empty());
    assert!(window.answered(false).is_empty());
    assert_eq!(window.question(), None);
    assert!(window.is_still());
    window.sync();
    assert!(puts_together(&window.answered(true)));

    // Without the trash what gives way is lost too; and what does not show is told.
    let mut window = two.window();
    window.go_by(Mode::Mirror);
    window.keep(false);
    window.show(Kind::OnlyRight, false);
    window.sync();
    let asked = Question {
        deletes: [0, 2],
        for_good: 3,
        hidden: 2,
        ..Question::default()
    };
    assert_eq!(window.question(), Some(&asked));
    assert!(asked.is_grave());

    // The right side has no trash: it cannot keep anything, whatever is wished.
    two.trash = [true, false];
    let mut window = two.window();
    assert_eq!(window.keeps(), (true, true));
    window.sync();
    let asked = Question {
        for_good: 1,
        no_trash: true,
        ..Question::default()
    };
    assert_eq!(window.question(), Some(&asked));
    two.trash = [false; 2];
    assert_eq!(two.window().keeps(), (false, false));
}

#[test]
fn nothing_changes_behind_a_question() {
    let two = Two::new(&[
        ("same", 1),
        ("l:a", 1),
        ("r:b", 1),
        ("in/x", 1),
        ("l:in/y", 1),
    ]);
    let mut window = two.window();
    window.show(Kind::OnlyLeft, false);
    window.sync();
    let asked = *window.question().expect("a question");
    assert_eq!((asked.deletes, asked.hidden), ([0, 0], 2));
    let before = (window.look(), window.sums(), window.shows());
    // A screen reader's own way to press a button does not stop at what lies over it.
    window.go_by(Mode::Mirror);
    window.keep(false);
    window.show(Kind::OnlyLeft, true);
    window.choose(Choice::ToLeft);
    window.click(0, false, false);
    window.press_for_menu(0);
    window.fold(0);
    let effects = [
        window.open(0),
        window.compare_by(true),
        window.swap(),
        window.again(),
        window.sync(),
    ];
    assert!(effects.iter().all(Vec::is_empty), "{effects:?}");
    assert_eq!((window.look(), window.sums(), window.shows()), before);
    assert_eq!(
        (window.mode(), window.keeps()),
        (Mode::Update, (true, true))
    );
    assert_eq!(window.question(), Some(&asked));
    assert!(puts_together(&window.answered(true)));
}

#[test]
fn what_was_chosen_by_hand_outlasts_another_comparison() {
    let two = Two::new(&[("same", 1), ("same2", 1), ("r:keep", 1), ("r:old", 1)]);
    let mut window = two.window();
    window.go_by(Mode::Mirror);
    window.click(0, false, false);
    press(&mut window, &[Key::Skip]);
    let kept = ["keep OnlyRight!*<", "old OnlyRight del"];
    assert_eq!(picture(&window), kept);
    // Again, by another basis, after a sync from elsewhere, and after a comparison that was stopped.
    let kept = ["keep OnlyRight!", "old OnlyRight del"];
    let effects = window.again();
    two.compare(&mut window, &effects);
    assert_eq!(picture(&window), kept);
    let effects = window.compare_by(true);
    two.compare(&mut window, &effects);
    assert_eq!(picture(&window), kept);
    window.again();
    window.stop();
    let effects = window.again();
    two.compare(&mut window, &effects);
    assert_eq!(
        (picture(&window), window.note()),
        (kept.map(String::from).to_vec(), None)
    );

    // What was to be copied is another thing by now: that is said.
    let effects = window.compare_by(false);
    two.compare(&mut window, &effects);
    window.go_by(Mode::Update);
    assert_eq!(window.note(), Some(Note::ChoicesGone(1)));
    window.click(0, false, false);
    press(&mut window, &[Key::ToLeft]);
    two.write("left", "keep", 5);
    let effects = window.again();
    two.compare(&mut window, &effects);
    assert_eq!(picture(&window), ["keep LeftNewer >>", "old OnlyRight"]);
    assert_eq!(window.note(), Some(Note::ChoicesLost(1)));

    // The other way round it means another thing.
    window.click(0, false, false);
    press(&mut window, &[Key::Skip]);
    let effects = window.swap();
    two.compare(&mut window, &effects);
    assert_eq!(window.note(), Some(Note::ChoicesGone(1)));
    assert_eq!(window.table().expect("a table").chosen_by_hand(), 0);
}

#[test]
fn losing_more_than_half_of_a_side_is_said() {
    let two = Two::new(&[("same", 1), ("r:a", 1), ("r:b", 1)]);
    let mut window = two.window();
    window.go_by(Mode::Mirror);
    window.sync();
    let question = window.question().expect("a question");
    assert_eq!(question.most, [false, true]);
    assert!(question.is_grave());
}

/// The window waits for the job `id` of `window`.
fn syncing(window: &mut Comparing, id: JobId) -> JobSpec {
    let effects = window.sync();
    let [CompareEffect::Work { compared, plan }] = effects.as_slice() else {
        panic!("the work, not {effects:?}");
    };
    let effects = window.planned(Some(plan.work(compared)));
    let [CompareEffect::Submit(asked)] = effects.as_slice() else {
        panic!("a job, not {effects:?}");
    };
    let spec = JobSpec::Sync(Box::new(rf_jobs::SyncSpec {
        left: asked.left.clone(),
        right: asked.right.clone(),
        work: asked.work.clone(),
        trash: asked.trash,
        errors: rf_jobs::ErrorPolicy::Continue,
        verify: rf_jobs::Verify::No,
    }));
    assert!(!window.can_stop(), "it has no number yet");
    window.job_started(&spec, id);
    assert!(window.can_stop());
    spec
}

#[test]
fn the_window_follows_its_job_and_compares_again_after_it() {
    let two = Two::new(&[("l:a", 1)]);
    let mut window = two.window();
    let spec = syncing(&mut window, JobId(7));
    let done = |window: &Comparing| match window.now() {
        Now::Syncing { done, .. } => *done,
        now => panic!("{now:?}"),
    };
    window.job_goes_on(JobId(6), 0.9);
    assert!(done(&window) < 0.1);
    window.job_goes_on(JobId(7), 0.5);
    assert!((done(&window) - 0.5).abs() < 0.01);
    // It waits for an answer, and goes on.
    window.job_is(JobId(6), JobState::Paused);
    assert!(matches!(
        window.now(),
        Now::Syncing {
            state: JobState::Running,
            ..
        }
    ));
    window.job_is(JobId(7), JobState::Waiting);
    assert!(matches!(
        window.now(),
        Now::Syncing {
            state: JobState::Waiting,
            ..
        }
    ));
    window.job_is(JobId(7), JobState::Running);
    // Nothing of the comparison changes meanwhile.
    window.go_by(Mode::Mirror);
    assert_eq!(window.mode(), Mode::Update);
    assert!(window.again().is_empty() && window.swap().is_empty() && window.sync().is_empty());
    assert!(matches!(
        window.stop().as_slice(),
        [CompareEffect::Cancel(JobId(7))]
    ));

    let mut report = JobReport::new(JobId(7), &spec);
    report.outcome = Outcome::Completed;
    let effects = window.job_ended(&report);
    assert_eq!(window.note(), Some(Note::Done));
    two.write("right", "a", 1);
    two.compare(&mut window, &effects);
    assert!(window.table().expect("a table").is_alike());
    // Its undo makes the folders other ones again, and so does a sync of them from elsewhere.
    let undo = |by| {
        JobSpec::Undo(UndoRecord::Synced {
            items: 1,
            steps: vec![UndoRecord::Created {
                path: two.at("right/a"),
                kind: rf_jobs::CreateKind::Dir,
            }],
            by,
        })
    };
    // That of hard links changes no contents.
    let links = undo(SyncedBy::Links);
    let effects = window.job_ended(&JobReport::new(JobId(9), &links));
    assert!(effects.is_empty(), "{effects:?}");
    let undo = undo(SyncedBy::Sync);
    for spec in [undo, spec.clone()] {
        let effects = window.job_ended(&JobReport::new(JobId(9), &spec));
        assert!(matches!(effects.as_slice(), [CompareEffect::Compare(_)]));
        two.compare(&mut window, &effects);
        // What was being read meanwhile is of before it, and so is what is asked.
        window.again();
        let effects = window.job_ended(&JobReport::new(JobId(9), &spec));
        assert!(matches!(effects.as_slice(), [CompareEffect::Compare(_)]));
        two.write("left", "b", 1);
        two.compare(&mut window, &effects);
        window.show(Kind::OnlyLeft, false);
        window.sync();
        assert!(window.question().is_some());
        let effects = window.job_ended(&JobReport::new(JobId(9), &spec));
        assert!(window.question().is_none());
        two.compare(&mut window, &effects);
        window.show(Kind::OnlyLeft, true);
    }
    assert_eq!(window.note(), Some(Note::Done), "that of its own job alone");
}

#[test]
fn a_job_that_did_not_start_or_had_nothing_to_do_leaves_the_table() {
    let two = Two::new(&[("l:a", 1)]);
    let mut window = two.window();
    window.sync();
    assert!(window.planned(Some(Work::default())).is_empty());
    assert!(window.can_sync());
    window.sync();
    window.failed();
    assert!(window.can_sync());
    // It can be stopped before there is a job: the window stays, and says so.
    window.sync();
    let effects = window.key(Key::Back, 3);
    assert!(matches!(effects.as_slice(), [CompareEffect::Stop]));
    assert_eq!(window.note(), Some(Note::Cancelled));
    assert!(window.planned(Some(Work::default())).is_empty() && window.can_sync());
    let effects = window.sync();
    let [CompareEffect::Work { compared, plan }] = effects.as_slice() else {
        panic!("the work, not {effects:?}");
    };
    assert_eq!(window.planned(Some(plan.work(compared))).len(), 1);
    window.not_started();
    assert!(window.can_sync());
}

#[test]
fn a_comparison_can_be_stopped_and_what_comes_of_it_is_not_looked_at() {
    let two = Two::new(&[("l:a", 1)]);
    let mut window = two.window();
    let before = window.look();
    let effects = window.again();
    assert!(window.is_busy() && window.can_stop() && !window.can_sync());
    // What showed stays until then.
    assert_eq!(window.look(), before);
    window.stage(Stage::Reading { items: 5 });
    assert!(matches!(window.stop().as_slice(), [CompareEffect::Stop]));
    assert!(matches!(window.now(), Now::Stopped) && window.table().is_none());
    assert_ne!(window.look(), before);
    let [CompareEffect::Compare(_)] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    window.told(Err(Refused::SameFolder));
    assert!(matches!(window.now(), Now::Stopped));
    // Escape stops it too, and then closes the window.
    window.again();
    assert!(matches!(
        window.key(Key::Back, 3).as_slice(),
        [CompareEffect::Stop]
    ));
    assert!(matches!(
        window.key(Key::Back, 3).as_slice(),
        [CompareEffect::Close]
    ));
    window.again();
    window.told(Err(Refused::SameFolder));
    assert!(matches!(window.now(), Now::Refused(Refused::SameFolder)));
    assert!(!window.is_busy());
}

#[test]
fn the_folders_change_places_and_others_come_in_their_place() {
    let two = Two::new(&[("l:a", 1)]);
    let mut window = two.window();
    window.go_by(Mode::Mirror);
    let look = window.look();
    let effects = window.swap();
    assert!(window.table().is_none(), "it was of the other way round");
    two.compare(&mut window, &effects);
    assert_eq!(picture(&window), ["a OnlyRight del"]);
    let effects = window.compare_by(true);
    assert!(matches!(
        effects.as_slice(),
        [CompareEffect::Compare(Request { content: true, .. })]
    ));
    assert!(window.compare_by(true).is_empty());

    // The same two stay as they are, unless there is nothing to see of them.
    let same = window.go_to(two.at("right"), two.at("left"));
    assert!(same.is_empty() && window.is_busy() && window.by_content());
    window.stop();
    let same = window.go_to(two.at("right"), two.at("left"));
    assert!(matches!(same.as_slice(), [CompareEffect::Compare(_)]));
    let effects = window.go_to(two.at("left"), two.at("right"));
    assert!(window.table().is_none() && window.look() != look);
    two.compare(&mut window, &effects);
    assert_eq!((window.mode(), window.by_content()), (Mode::Update, false));
    assert_eq!(picture(&window), ["a OnlyLeft >>"]);

    // While its job runs, the two stay either way round, and only others take their place.
    syncing(&mut window, JobId(3));
    for (left, right) in [("left", "right"), ("right", "left")] {
        assert!(window.go_to(two.at(left), two.at(right)).is_empty());
        assert!(window.can_stop());
    }
    fs::create_dir(two.dir.path().join("third")).expect("a folder");
    let effects = window.go_to(two.at("left"), two.at("third"));
    assert!(matches!(effects.as_slice(), [CompareEffect::Compare(_)]));
}

#[test]
fn an_item_shows_in_the_panes_where_it_is() {
    let two = Two::new(&[("l:in/a", 1), ("in/b", 1)]);
    let mut window = two.window();
    // A folder folds; an item of it is where it is, on the side that has it.
    window.click(0, false, false);
    assert!(window.open(0).is_empty());
    assert_eq!(picture(&window), ["+in*<"]);
    window.open(0);
    window.click(1, false, false);
    let effects = window.open(1);
    let [CompareEffect::Show([Some(left), None])] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!(left, &two.at("left/in").join("a").unwrap());
    window.click(0, false, false);
    let effects = window.key(Key::Show, 3);
    let [CompareEffect::Show([Some(left), Some(right)])] = effects.as_slice() else {
        panic!("{effects:?}");
    };
    assert_eq!((left, right), (&two.at("left/in"), &two.at("right/in")));
}
