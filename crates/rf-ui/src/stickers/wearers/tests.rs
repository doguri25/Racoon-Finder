use rf_core::VPath;

use super::super::disks::DiskSeen;
use super::super::file::to_text;
use super::super::past::Turned;
use super::super::tests::{add, at, give, items, label_at, tag, whole};
use super::super::{Label, Proof};
use super::*;
use crate::stickers::meet::Met;

const RED: Wears = Wears::Label(Label::Red);

/// The disk `id` is at `root`.
fn disk(id: &str, root: &str) -> DiskSeen {
    DiskSeen::new(Some(id.to_owned()), at(root), true)
}

/// The engine has done nothing yet.
fn order() -> HistoryOrder {
    HistoryOrder {
        undo: None,
        redo: None,
        next: 0,
        jobs: 0,
    }
}

/// `stickers` in the next run: no disk was seen yet.
fn read_again(stickers: &Stickers) -> Stickers {
    whole(&to_text(stickers))
}

/// Two sticks that were at the root `e` one after another, each with a red file `doc/a` of its own; the
/// second is there.
fn two_sticks() -> Stickers {
    let mut all = Stickers::default();
    for id in ["one", "two"] {
        all.disk_seen(&disk(id, "e"));
        all.change(&items("e/doc", &["a"]), &give(Label::Red));
        all.meet_them(vec![Met::Renewed {
            path: at("e/doc/a"),
            proof: Proof::default(),
            as_of: None,
        }]);
    }
    all
}

/// Where the items are that wear `what`, and whether each is there.
fn places(all: &Stickers, what: &Wears) -> Vec<(VPath, bool)> {
    let wearers = all.wearers(what).into_iter();
    wearers
        .map(|wearer| (wearer.kept.path, wearer.here))
        .collect()
}

fn undo(all: &mut Stickers) -> Option<Turned> {
    all.turn(false, order())
}

#[test]
fn all_that_wears_it_is_listed_be_its_disk_there_or_not() {
    let all = two_sticks();
    let path = at("e/doc/a");
    let mut found = places(&all, &RED);
    found.sort_by_key(|(_, here)| *here);
    assert_eq!(found, [(path.clone(), false), (path, true)]);

    let wearers = all.wearers(&RED);
    let on = |id: &str| {
        let seen = disk(id, "e");
        let on: Vec<bool> = wearers.iter().map(|one| all.is_on(one, &seen)).collect();
        on.iter().filter(|on| **on).count()
    };
    assert_eq!((on("one"), on("two"), on("three")), (1, 1, 0));
    let names: HashSet<_> = wearers.iter().map(|one| all.away_name(one)).collect();
    assert_eq!(names.len(), 2, "two rows");
}

#[test]
fn what_was_just_given_is_on_the_disk_that_is_there() {
    let mut all = Stickers::default();
    all.change(&items("e/doc", &["a"]), &give(Label::Red));
    let wearers = all.wearers(&RED);
    assert!(wearers[0].here);
    assert!(all.is_on(&wearers[0], &disk("one", "e")));

    // Not once it is known which it was.
    all.disk_seen(&disk("one", "e"));
    all.meet_them(vec![Met::Renewed {
        path: at("e/doc/a"),
        proof: Proof::default(),
        as_of: None,
    }]);
    let wearers = all.wearers(&RED);
    assert!(all.is_on(&wearers[0], &disk("one", "e")));
    assert!(!all.is_on(&wearers[0], &disk("two", "e")));
}

#[test]
fn what_changed_since_a_list_was_made_is_told() {
    let mut all = Stickers::default();
    all.disk_seen(&disk("one", "e"));
    all.change(&items("e/doc", &["a", "b"]), &give(Label::Red));
    let old = all.clone();
    assert_eq!(all.worn_since(&old, &RED, 10), WornSince::default());

    // Something else changed.
    all.change(&items("e/doc", &["c"]), &give(Label::Blue));
    all.change(&items("e/other", &["a"]), &add(&["trip"]));
    assert_eq!(all.worn_since(&old, &RED, 10), WornSince::default());

    all.change(&items("e/doc", &["a"]), &give(Label::Blue));
    let since = all.worn_since(&old, &RED, 10);
    assert!(since.gone.contains(&row_name(&at("e/doc/a"))) && !since.more);
    assert!(!since.gone.contains(&row_name(&at("e/doc/b"))));

    all.change(&items("e/new", &["x"]), &give(Label::Red));
    assert!(all.worn_since(&old, &RED, 10).more);

    // Too many to look through.
    assert!(all.worn_since(&old, &RED, 1).more);

    // A disk went.
    let before = all.clone();
    all.disk_gone(&at("e"));
    assert!(all.worn_since(&before, &RED, 10).more);
    assert!(!all.worn_since(&before, &Wears::Label(Label::Gray), 10).more);
}

#[test]
fn a_tag_renamed_has_the_new_name_everywhere_and_back() {
    let (from, to) = (tag("trip"), tag("journey"));
    let mut all = two_sticks();
    all.change(&items("e/doc", &["a", "b"]), &add(&["x", "trip", "y"]));
    let mut all = read_again(&all);
    all.disk_seen(&disk("one", "e"));
    all.change(&items("e/doc", &["c"]), &add(&["trip"]));
    let before = all.used();

    let changed = all.rename_tag(&from, to.clone(), order());

    assert_eq!((changed.items, changed.over), (3, 0));
    assert_eq!(places(&all, &Wears::Tag(from.clone())), []);
    let found = places(&all, &Wears::Tag(to.clone()));
    assert_eq!(found.iter().filter(|(_, here)| *here).count(), 1);
    assert_eq!(found.len(), 3, "on the stick that is not there too");
    let used = all.used();
    let tags: Vec<_> = used.tags().map(|(tag, n)| (tag.text(), n)).collect();
    assert_eq!(tags, [("journey", 3), ("x", 2), ("y", 2)]);
    all.disk_seen(&disk("two", "e"));
    let sticker = all.at(&at("e/doc/a")).expect("it has some");
    assert_eq!(sticker.tags_text(), "x, journey, y", "in its place");
    all.disk_seen(&disk("one", "e"));

    let turned = undo(&mut all).expect("a step");
    assert_eq!(turned.items(), 3);
    assert_eq!(all.used(), before);
    assert_eq!(places(&all, &Wears::Tag(from.clone())).len(), 3);
    assert_eq!(
        all.turn(true, order()).map(|turned| turned.items()),
        Some(3)
    );
    assert_eq!(places(&all, &Wears::Tag(to)).len(), 3);
    assert_eq!(all.used(), read_again(&all).used());
}

#[test]
fn a_tag_renamed_to_another_is_one_tag() {
    let mut all = Stickers::default();
    all.change(&items("e", &["a"]), &add(&["trip", "work"]));
    all.change(&items("e", &["b"]), &add(&["trip"]));
    all.change(&items("e", &["c"]), &add(&["Work"]));

    all.rename_tag(&tag("trip"), tag("WORK"), order());

    let text = |all: &Stickers, path: &str| all.at(&at(path)).map(Sticker::tags_text);
    for path in ["e/a", "e/b", "e/c"] {
        assert_eq!(text(&all, path).as_deref(), Some("work"), "once in {path}");
    }
    assert_eq!(all.used().tags().count(), 1);

    // The one that had it before keeps it.
    undo(&mut all).expect("a step");
    assert_eq!(text(&all, "e/a").as_deref(), Some("trip, work"));
    assert_eq!(text(&all, "e/b").as_deref(), Some("trip"));
    assert_eq!(text(&all, "e/c").as_deref(), Some("work"));
}

#[test]
fn a_tag_can_be_written_in_other_letters() {
    let mut all = Stickers::default();
    all.change(&items("e", &["a", "b"]), &add(&["trip"]));
    let text = |all: &Stickers| {
        let used = all.used();
        let tags: Vec<_> = used.tags().map(|(tag, _)| tag.text().to_owned()).collect();
        let worn = all.at(&at("e/a")).map(Sticker::tags_text);
        (tags.join(" "), worn.unwrap_or_default())
    };
    assert_eq!(all.rename_tag(&tag("trip"), tag("Trip"), order()).items, 2);
    assert_eq!(text(&all), ("Trip".to_owned(), "Trip".to_owned()));
    assert_eq!(undo(&mut all).map(|turned| turned.items()), Some(2));
    assert_eq!(text(&all), ("trip".to_owned(), "trip".to_owned()));
    // The same name again is no change.
    assert_eq!(all.rename_tag(&tag("trip"), tag("trip"), order()).items, 0);
}

#[test]
fn what_is_taken_off_everywhere_comes_back_with_one_undo() {
    let mut all = two_sticks();
    all.change(&items("e/doc", &["a"]), &add(&["trip"]));
    all.change(&items("e/doc", &["b"]), &give(Label::Blue));
    let before = all.used();

    assert_eq!(all.take_off_everywhere(&RED, order()).items, 2);

    assert_eq!(places(&all, &RED), []);
    assert_eq!(all.used().label(Label::Red), 0);
    let left = all.at(&at("e/doc/a")).map(Sticker::tags_text);
    assert_eq!(left.as_deref(), Some("trip"), "the rest stays");
    assert_eq!(label_at(&all, "e/doc/b"), Some(Label::Blue));
    all.disk_seen(&disk("one", "e"));
    assert_eq!(label_at(&all, "e/doc/a"), None, "nor on the other stick");

    // The first is there again, as it was then.
    all.disk_seen(&disk("two", "e"));

    let turned = undo(&mut all).expect("a step");
    assert_eq!(turned.items(), 2);
    assert_eq!(all.used(), before);
    assert_eq!(label_at(&all, "e/doc/a"), Some(Label::Red));
    all.disk_seen(&disk("one", "e"));
    assert_eq!(label_at(&all, "e/doc/a"), Some(Label::Red));
    assert_eq!(all.used(), read_again(&all).used());
}

#[test]
fn a_row_whose_disk_is_away_loses_what_it_wears_there() {
    let mut all = two_sticks();
    let away = all.wearers(&RED).into_iter().find(|one| !one.here);
    let names = HashSet::from([all.away_name(&away.expect("one is away"))]);
    let (_, step) = all.change_in_step(
        &items("e/doc", &["b"]),
        &give(Label::Blue),
        Said::Label,
        order(),
        None,
    );

    assert_eq!(all.take_off_away(&names, &RED, order(), step).items, 1);

    assert_eq!(places(&all, &RED), [(at("e/doc/a"), true)], "that stays");
    // Both are one step.
    let turned = undo(&mut all).expect("a step");
    assert_eq!(turned.items(), 2);
    assert_eq!(turned.paths, [at("e/doc/b")], "no look at the other disk");
    assert_eq!(places(&all, &RED).len(), 2);
    assert_eq!(label_at(&all, "e/doc/b"), None);
}

#[test]
fn a_job_on_the_disk_that_is_there_moves_nothing_of_the_one_that_is_not() {
    let mut all = two_sticks();
    all.change(&items("e/doc", &["a"]), &add(&["trip"]));
    all.take_off_everywhere(&RED, order());
    super::super::tests::moved_by_a_job(&mut all, &[("e/doc/a", "e/doc/z")]);
    undo(&mut all).expect("a step");
    let mut found = places(&all, &RED);
    found.sort_by_key(|(_, here)| *here);
    assert_eq!(found, [(at("e/doc/a"), false), (at("e/doc/z"), true)]);
}
