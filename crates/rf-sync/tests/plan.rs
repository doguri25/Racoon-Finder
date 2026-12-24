//! What is done to make two folders alike (SYNC-02, SYNC-03).

mod common;

use std::collections::BTreeMap;

use common::{Two, at};
use proptest::prelude::*;
use rf_core::{EntryKind, VPath};
use rf_sync::Side::{Left, Right};
use rf_sync::{Act, Choice, Compared, Found, Mode, Offers, Plan, Seen, State, Work};
use rf_vfs::{CancelToken, Vfs};

/// A file of every state, and folders that one side alone has.
fn all_states() -> Two {
    let two = Two::new();
    two.both("same", "abc", 0)
        .put(Left, "left", "abc", 0)
        .put(Right, "right", "abc", 0)
        .put(Left, "left newer", "abc", 100)
        .put(Right, "left newer", "abcd", 0)
        .put(Left, "right newer", "abc", 0)
        .put(Right, "right newer", "abcd", 100)
        .put(Left, "differs", "abc", 0)
        .put(Right, "differs", "abcd", 0)
        .put(Left, "new/a/file", "abc", 0)
        .put(Left, "new/b", "abc", 0)
        .put(Right, "old/file", "abcdef", 50)
        .put(Right, "old/deep/file", "abc", 70);
    two
}

fn row(compared: &Compared, path: &str) -> usize {
    let is_it = |&at: &usize| {
        let whole = compared.path(at, Left).unwrap();
        whole == below(&compared.left, path)
    };
    (0..compared.rows.len()).find(is_it).unwrap()
}

fn below(root: &VPath, path: &str) -> VPath {
    path.split('/')
        .fold(root.clone(), |above, name| above.join(name).unwrap())
}

/// `work` in words: `left/new > right/new`, `make right/new`, `delete right/old`.
fn told(two: &Two, work: &Work) -> Vec<String> {
    let name = |path: &VPath| {
        let path = path.as_local().unwrap();
        let path = path.strip_prefix(two.root.path()).unwrap();
        path.to_str().unwrap().replace('\\', "/")
    };
    let mut told: Vec<_> = work
        .folders
        .iter()
        .map(|it| format!("make {}", name(&it.to)))
        .collect();
    told.extend(work.copies.iter().map(|it| {
        let over = if it.over.is_some() { " over it" } else { "" };
        format!("{} > {}{over}", name(&it.from), name(&it.to))
    }));
    let deletes = work.deletes.iter();
    told.extend(deletes.map(|it| format!("delete {}", name(&it.path))));
    told
}

#[test]
fn each_way_says_what_is_done_with_each_state() {
    let two = all_states();
    let compared = two.compared();
    let done = |mode| told(&two, &Plan::of(&compared, mode).work(&compared));
    let to_right = [
        "left/new > right/new",
        "left/differs > right/differs over it",
        "left/left > right/left",
        "left/left newer > right/left newer over it",
    ];
    assert_eq!(done(Mode::Update), to_right);
    let mut mirror = to_right.to_vec();
    mirror.extend([
        "left/right newer > right/right newer over it",
        "delete right/old",
        "delete right/right",
    ]);
    assert_eq!(done(Mode::Mirror), mirror);
    assert_eq!(
        done(Mode::Both),
        [
            "left/new > right/new",
            "right/old > left/old",
            "left/left > right/left",
            "left/left newer > right/left newer over it",
            "right/right > left/right",
            "right/right newer > left/right newer over it",
        ]
    );
    let plan = Plan::of(&compared, Mode::Both);
    assert_eq!(plan.act(row(&compared, "differs")), Act::Choose);
    assert_eq!(plan.act(row(&compared, "same")), Act::Leave);
}

#[test]
fn a_plan_is_told_in_numbers_and_with_what_was_seen() {
    let two = all_states();
    let compared = two.compared();
    let plan = Plan::of(&compared, Mode::Mirror);
    let sums = plan.sums(&compared);
    let right = sums.to_right;
    assert_eq!((right.files, right.folders, right.bytes), (6, 2, 18));
    assert_eq!(
        (sums.replaced_right, sums.to_choose, sums.troubles),
        (3, 0, 0)
    );
    let deleted = sums.deleted_right;
    assert_eq!((deleted.files, deleted.folders, deleted.bytes), (3, 2, 12));
    assert_eq!(sums.deletes(), 5);
    assert!(sums.to_left.is_empty() && sums.deleted_left.is_empty() && !sums.is_empty());
    let both = Plan::of(&compared, Mode::Both).sums(&compared);
    assert_eq!((both.to_choose, both.deletes()), (1, 0));
    assert_eq!((both.replaced_right, both.replaced_left), (1, 1));

    let work = plan.work(&compared);
    assert_eq!(work.copies[0].over, None);
    let over = work.copies.iter().find_map(|copy| copy.over);
    let file = |size, seconds| Seen::File {
        size,
        modified: Some(at(seconds)),
    };
    assert_eq!(over, Some(file(4, 0)));
    let seen: Vec<_> = work.deletes.iter().map(|it| it.seen).collect();
    assert!(matches!(seen[0], Seen::Folder { items: 3, .. }));
    assert_eq!(seen[1..], [file(3, 0)]);
}

/// What `path` is now, as a job looks at it before it takes it away.
fn now(path: &VPath) -> Option<Seen> {
    let vfs = Vfs::with_local();
    let provider = vfs.provider(path).unwrap();
    let entry = provider.stat(path).unwrap();
    Seen::now(&*provider, path, &entry, &CancelToken::new()).unwrap()
}

#[test]
fn what_is_to_be_deleted_is_known_again_until_it_changes() {
    let two = Two::new();
    two.put(Right, "old/a.txt", "one", 0);
    two.put(Right, "old/in/b.txt", "two", 50);
    two.dir(Right, "old/empty");
    let seen = |two: &Two| {
        let compared = two.compared();
        let work = Plan::of(&compared, Mode::Mirror).work(&compared);
        work.deletes[0].clone()
    };
    let old = seen(&two);
    assert_eq!(now(&old.path), Some(old.seen));
    // The file a copy is writing there is none of the folder, for the comparison as for the look.
    two.put(Right, "old/in/.rf-00000000000000aa-1.rfpart", "half", 0);
    assert_eq!(now(&old.path), Some(old.seen));
    two.put(Right, "old/in/b.txt", "Two", 51);
    assert_ne!(now(&old.path), Some(old.seen));
    two.put(Right, "old/in/b.txt", "two", 50);
    assert_eq!(now(&old.path), Some(old.seen));
    // One of the same size behind one that is newer, a new name, and a time of another.
    two.put(Right, "old/a.txt", "two", 10);
    assert_ne!(now(&old.path), Some(old.seen));
    two.put(Right, "old/a.txt", "one", 0);
    let folder = two.folder(Right).join("old");
    std::fs::rename(folder.join("a.txt"), folder.join("A.txt")).unwrap();
    assert_ne!(now(&old.path), Some(old.seen));
    std::fs::rename(folder.join("A.txt"), folder.join("a.txt")).unwrap();
    assert_eq!(now(&old.path), Some(old.seen));
    two.put(Right, "old/in/new.txt", "", 0);
    assert_ne!(now(&old.path), Some(old.seen));
}

/// The journal keeps what a folder was, and another run of the app has to come to the same.
#[test]
fn the_marks_of_a_folder_are_the_same_in_every_run() {
    let two = Two::new();
    two.put(Right, "old/a.txt", "one", 0);
    two.put(Right, "old/in/b.txt", "two", 50);
    let compared = two.compared();
    let work = Plan::of(&compared, Mode::Mirror).work(&compared);
    let marks = 5_097_259_452_763_911_488;
    assert_eq!(work.deletes[0].seen, Seen::Folder { items: 3, marks });
}

#[test]
fn the_user_says_otherwise_for_a_row() {
    let two = all_states();
    let compared = two.compared();
    let mut plan = Plan::of(&compared, Mode::Both);
    let act = |plan: &Plan, path: &str| plan.act(row(&compared, path));
    for (path, choice, then) in [
        ("differs", Choice::ToLeft, Act::ToLeft),
        ("left", Choice::Delete, Act::DeleteLeft),
        ("right", Choice::Delete, Act::DeleteRight),
        ("right newer", Choice::ToRight, Act::ToRight),
        ("left newer", Choice::Leave, Act::Leave),
        // What cannot be done changes nothing.
        ("same", Choice::ToRight, Act::Leave),
        ("left newer", Choice::Delete, Act::Leave),
        ("left", Choice::ToLeft, Act::DeleteLeft),
        ("left", Choice::Planned, Act::ToRight),
        ("differs", Choice::Planned, Act::Choose),
    ] {
        plan.choose(&compared, row(&compared, path), choice);
        assert_eq!(act(&plan, path), then, "{path} {choice:?}");
    }
    plan = Plan::of(&compared, Mode::Update);
    plan.choose(&compared, row(&compared, "new"), Choice::Leave);
    assert_eq!(act(&plan, "new/a/file"), Act::Leave);
}

#[test]
fn a_folder_goes_along_with_what_is_below_it() {
    let two = all_states();
    let compared = two.compared();
    let mut plan = Plan::of(&compared, Mode::Mirror);
    let done = |plan: &Plan| {
        let mut told = told(&two, &plan.work(&compared));
        told.retain(|it| it.contains("new/") || it.contains("/new") || it.contains("old"));
        told
    };
    // One of what is in it stays, so it is made for the others.
    plan.choose(&compared, row(&compared, "new/b"), Choice::Leave);
    assert_eq!(
        done(&plan)[..2],
        ["make right/new", "left/new/a > right/new/a"]
    );
    // One of what is in it goes after all.
    plan.choose(&compared, row(&compared, "new"), Choice::Leave);
    plan.choose(&compared, row(&compared, "new/a/file"), Choice::ToRight);
    assert_eq!(
        done(&plan)[..2],
        ["make right/new", "left/new/a > right/new/a"]
    );
    // One of what is in it stays, so it is not deleted, nor counted.
    let before = plan.sums(&compared).deleted_right;
    plan.choose(&compared, row(&compared, "old/deep/file"), Choice::Leave);
    assert_eq!(done(&plan).last().unwrap(), "delete right/old/file");
    let now = plan.sums(&compared).deleted_right;
    assert_eq!((now.files, now.folders), (before.files - 1, 0));
    // And goes the other way.
    plan.choose(&compared, row(&compared, "old/deep/file"), Choice::ToLeft);
    let told = done(&plan);
    for one in ["make left/old", "right/old/deep > left/old/deep"] {
        assert!(told.iter().any(|it| it == one), "{told:?}");
    }
}

#[test]
fn what_the_user_chose_outlasts_another_comparison() {
    let two = all_states();
    two.put(Right, "older/file", "abc", 0)
        .put(Right, "older/keep", "abc", 0);
    let was = two.compared();
    let mut then = Plan::of(&was, Mode::Mirror);
    for (path, choice) in [
        ("right", Choice::Leave),
        ("left newer", Choice::ToLeft),
        ("right newer", Choice::ToLeft),
        ("differs", Choice::Leave),
        ("old/deep", Choice::ToLeft),
        ("older/keep", Choice::Leave),
        ("new/a", Choice::Delete),
    ] {
        then.choose(&was, row(&was, path), choice);
    }
    let again = |two: &Two| {
        let compared = two.compared();
        let mut plan = Plan::of(&compared, Mode::Mirror);
        let lost = plan.choose_as(&compared, &was, &then);
        (told(two, &plan.work(&compared)), lost)
    };
    // Nothing changed: the plan is the one it was.
    assert_eq!(again(&two), (told(&two, &then.work(&was)), 0));

    // What was left alone is so whatever became of it, with what is new in a folder it is in.
    two.put(Left, "right", "newer than the right one", 200)
        .put(Right, "older/new", "abc", 0)
        .put(Left, "new/a/more", "abc", 0)
        .put(Right, "old/deep/more", "abc", 0)
        // What was to go to the left is the newer one there now.
        .put(Left, "right newer", "changed", 300)
        // And this is alike.
        .put(Left, "left newer", "abcd", 0);
    let (work, lost) = again(&two);
    assert_eq!(lost, 1);
    assert_eq!(
        work,
        [
            "make right/new",
            "make left/old",
            "left/new/b > right/new/b",
            "right/old/deep > left/old/deep",
            "left/left > right/left",
            "left/right newer > right/right newer over it",
            "delete left/new/a/file",
            "delete right/old/file",
            "delete right/older/file",
        ]
    );
}

#[test]
fn what_can_be_chosen_is_told() {
    let two = all_states();
    two.put(Left, "mixed/a", "", 0).put(Right, "mixed/b", "", 0);
    two.both("alike/a", "", 0);
    let compared = two.compared();
    let plan = Plan::of(&compared, Mode::Update);
    let offers = |path| {
        let offers: Offers = plan.offers(&compared, row(&compared, path));
        (offers.to_right, offers.to_left, offers.delete)
    };
    assert_eq!(offers("new"), (true, false, true));
    assert_eq!(offers("right"), (false, true, true));
    assert_eq!(offers("differs"), (true, true, false));
    assert_eq!(offers("same"), (false, false, false));
    assert_eq!(offers("mixed"), (true, true, false));
    assert_eq!(offers("alike"), (false, false, false));
}

/// What is on one side: the text and the time of each file, and `None` for a folder.
type Files = BTreeMap<String, Option<(u8, u64)>>;

/// A few files with names and folders that the two sides are likely to share.
fn files() -> impl Strategy<Value = Files> {
    let path = prop::sample::select(vec![
        "a", "b", "f/a", "f/b", "f/g/a", "f/g/b", "h/a", "h/g/a", "h/g/k/b",
    ]);
    let file = (path, (0_u8..3, 0_u64..3));
    prop::collection::vec(file, 0..9).prop_map(|files| {
        let mut all = Files::new();
        for (path, (size, time)) in files {
            for (end, _) in path.match_indices('/') {
                all.insert(path[..end].to_owned(), None);
            }
            // Times far enough apart to be told apart.
            all.insert(path.to_owned(), Some((size, time * 100)));
        }
        all
    })
}

fn written(left: &Files, right: &Files) -> Two {
    let two = Two::new();
    for (side, files) in [(Left, left), (Right, right)] {
        for (path, file) in files {
            match file {
                Some((size, time)) => two.put(side, path, &"x".repeat((*size).into()), *time),
                None => two.dir(side, path),
            };
        }
    }
    two
}

/// Does `work` on two sides that are no more than their names.
fn done(two: &Two, work: &Work, sides: &mut [Files; 2]) {
    let place = |path: &VPath| {
        let whole = path.as_local().unwrap();
        for (at, side) in [Left, Right].into_iter().enumerate() {
            if let Ok(rest) = whole.strip_prefix(two.folder(side)) {
                return (at, rest.to_str().unwrap().replace('\\', "/"));
            }
        }
        panic!("outside of both");
    };
    let is_in = |path: &str, folder: &str| {
        let rest = path.strip_prefix(folder);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    for folder in &work.folders {
        let (side, path) = place(&folder.to);
        let (other, same) = place(&folder.from);
        assert!(other != side && same == path && sides[other].contains_key(&same));
        let above = path.rsplit_once('/').map(|(above, _)| above.to_owned());
        assert!(above.is_none_or(|above| sides[side].contains_key(&above)));
        assert!(sides[side].insert(path, None).is_none(), "made twice");
    }
    for copy in &work.copies {
        let ((from, one), (to, other)) = (place(&copy.from), place(&copy.to));
        let above = other.rsplit_once('/').map(|(above, _)| above.to_owned());
        assert!(above.is_none_or(|above| sides[to].contains_key(&above)));
        assert_eq!(sides[to].contains_key(&other), copy.over.is_some());
        let go: Vec<_> = sides[from]
            .iter()
            .filter(|(path, _)| is_in(path, &one))
            .map(|(path, file)| (format!("{other}{}", &path[one.len()..]), *file))
            .collect();
        assert_ne!(go, []);
        sides[to].extend(go);
    }
    for delete in &work.deletes {
        let (side, path) = place(&delete.path);
        let before = sides[side].len();
        sides[side].retain(|other, _| !is_in(other, &path));
        let gone = u64::try_from(before - sides[side].len()).unwrap();
        match delete.seen {
            Seen::Folder { items, .. } => assert_eq!(gone, items + 1),
            Seen::File { .. } | Seen::Link { .. } => assert_eq!(gone, 1),
        }
    }
}

fn choice() -> impl Strategy<Value = Choice> {
    prop::sample::select(vec![
        Choice::ToRight,
        Choice::ToLeft,
        Choice::Delete,
        Choice::Leave,
        Choice::Planned,
    ])
}

/// What a comparison looks at: not the time of a folder, which Windows may tell late in a listing.
fn looked_at(found: Option<&Found>) -> Option<Found> {
    let mut found = found?.clone();
    if found.kind == EntryKind::Dir {
        found.modified = None;
    }
    Some(found)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Every item of both sides has one row, and the sides changed over give the same rows with the
    /// sides changed over.
    #[test]
    fn a_comparison_is_whole_and_has_two_sides_alike(left in files(), right in files()) {
        let mut two = written(&left, &right);
        let compared = two.compared();
        for (side, files) in [(Left, &left), (Right, &right)] {
            let rows = compared.rows.iter().enumerate();
            let there: Vec<_> = rows
                .filter(|(_, row)| row.side(side).is_some())
                .map(|(at, _)| compared.path(at, side).unwrap())
                .collect();
            prop_assert_eq!(there.len(), files.len());
            for path in files.keys() {
                prop_assert!(there.contains(&below(compared.root(side), path)));
            }
        }
        std::mem::swap(&mut two.ask.left, &mut two.ask.right);
        let turned = two.compared();
        prop_assert_eq!(turned.rows.len(), compared.rows.len());
        for (row, other) in compared.rows.iter().zip(&turned.rows) {
            let state = match row.state {
                State::OnlyLeft => State::OnlyRight,
                State::OnlyRight => State::OnlyLeft,
                State::LeftNewer => State::RightNewer,
                State::RightNewer => State::LeftNewer,
                state => state,
            };
            prop_assert_eq!(other.state, state);
            prop_assert_eq!(looked_at(other.left.as_ref()), looked_at(row.right.as_ref()));
            prop_assert_eq!(looked_at(other.right.as_ref()), looked_at(row.left.as_ref()));
        }
    }

    /// The work does to each row what the plan says of it, and nothing to any other.
    #[test]
    fn the_work_is_what_the_plan_says(
        left in files(),
        right in files(),
        mode in prop::sample::select(vec![Mode::Update, Mode::Mirror, Mode::Both]),
        choices in prop::collection::vec((any::<prop::sample::Index>(), choice()), 0..6),
    ) {
        let two = written(&left, &right);
        let compared = two.compared();
        let mut plan = Plan::of(&compared, mode);
        if !compared.rows.is_empty() {
            for (at, choice) in choices {
                plan.choose(&compared, at.index(compared.rows.len()), choice);
            }
        }
        let work = plan.work(&compared);
        for (path, seen) in work.deletes.iter().map(|it| (&it.path, it.seen)) {
            prop_assert_eq!(now(path), Some(seen));
        }
        for copy in work.copies.iter().filter(|it| it.over.is_some()) {
            prop_assert_eq!(now(&copy.to), copy.over);
        }
        let before = [left, right];
        let mut after = before.clone();
        done(&two, &work, &mut after);
        let name = |at: usize| {
            let path = compared.path(at, Left).unwrap();
            let rest = path.as_local().unwrap().strip_prefix(two.folder(Left)).unwrap();
            rest.to_str().unwrap().replace('\\', "/")
        };
        let mut rows = 0;
        for at in 0..compared.rows.len() {
            let name = name(at);
            let was = [before[0].get(&name), before[1].get(&name)];
            let is = [after[0].get(&name), after[1].get(&name)];
            rows += usize::from(is[0].is_some()) + usize::from(is[1].is_some());
            match plan.act(at) {
                Act::ToRight => prop_assert_eq!(is, [was[0], was[0]]),
                Act::ToLeft => prop_assert_eq!(is, [was[1], was[1]]),
                Act::DeleteLeft => prop_assert_eq!(is, [None, was[1]]),
                Act::DeleteRight => prop_assert_eq!(is, [was[0], None]),
                Act::Leave | Act::Choose => prop_assert_eq!(is, was),
            }
        }
        prop_assert_eq!(rows, after[0].len() + after[1].len(), "nothing beside the rows");
        // And it is told as it is.
        let sums = plan.sums(&compared);
        prop_assert_eq!(sums.is_empty(), work.is_empty());
        let gone = work.deletes.iter().map(|it| match it.seen {
            Seen::Folder { items, .. } => items + 1,
            _ => 1,
        });
        prop_assert_eq!(sums.deletes(), gone.sum::<u64>());
        prop_assert_eq!(sums.replaced_right + sums.replaced_left, work.copies.iter().filter(|it| it.over.is_some()).count() as u64);
    }
}
