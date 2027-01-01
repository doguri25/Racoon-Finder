//! Who has handed in, who has not, and what is still open. All names and numbers are invented.

use std::collections::{HashMap, HashSet};

use rf_roster::matching::{Fit, Matcher, Why};
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::tally::State::{Ask, In, Out, Several};
use rf_roster::tally::{Copied, Counts, Settled, State, Tally, best_class, copied, tally};
use rf_roster::{Class, Roster, Who};

/// No files.
const NONE: [usize; 0] = [];

fn add(roster: &mut Roster, name: &str, room: u8, pupils: &[(u16, &str)]) {
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        number: Some(*number).filter(|number| *number > 0),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    let added = roster.add(Draft {
        name: name.to_owned(),
        grade: Some(3),
        room: Some(room),
        pupils: pupils.collect(),
    });
    added.expect("room for a class");
}

fn class_of(pupils: &[(u16, &str)]) -> Roster {
    let mut roster = Roster::default();
    add(&mut roster, "3-2", 2, pupils);
    roster
}

fn five() -> Roster {
    class_of(&[
        (1, "한별"),
        (3, "이바다"),
        (4, "최솔"),
        (7, "김민수"),
        (15, "김하늘"),
    ])
}

/// The pupil of the first class with this number.
fn who(roster: &Roster, number: u16) -> Who {
    let class = &roster.classes[0];
    let mut pupils = class.pupils.iter();
    let pupil = pupils.find(|pupil| pupil.number == Some(number));
    Who {
        class: class.id,
        pupil: pupil.expect("a pupil").id,
    }
}

fn of(roster: &Roster, files: &[&str], settled: &Settled) -> Tally {
    let classes: Vec<&Class> = roster.classes.iter().collect();
    let matcher = Matcher::new(&classes);
    let fits: Vec<Fit> = files.iter().map(|name| matcher.file(name, None)).collect();
    tally(&classes, &fits, settled)
}

fn plain(roster: &Roster, files: &[&str]) -> Tally {
    of(roster, files, &Settled::default())
}

fn states(tally: &Tally) -> Vec<State> {
    tally.lines.iter().map(|line| line.state).collect()
}

fn missing(roster: &Roster, tally: &Tally) -> Vec<u16> {
    let pupils = tally.missing().map(|who| roster.get(who).expect("a pupil"));
    pupils
        .map(|pupil| pupil.number.expect("a number"))
        .collect()
}

#[test]
fn every_pupil_has_a_line_in_the_order_of_the_list() {
    let roster = five();
    let tally = plain(&roster, &["15 김하늘.hwp", "1 한별.hwp"]);
    let lines: Vec<Who> = tally.lines.iter().map(|line| line.who).collect();
    let listed = [1, 3, 4, 7, 15].map(|number| who(&roster, number));
    assert_eq!(lines, listed);
    assert_eq!(states(&tally), [In, Out, Out, Out, In]);
    assert_eq!(tally.lines[0].files, [1]);
    assert_eq!(tally.lines[4].files, [0]);
    assert_eq!(tally.lines[1].files, NONE);
    assert_eq!(missing(&roster, &tally), [3, 4, 7]);
    let counts = Counts {
        all: 5,
        handed: 2,
        ..Counts::default()
    };
    assert_eq!(tally.counts(), counts);
}

#[test]
fn nothing_handed_in_is_everybody_missing() {
    let roster = five();
    let tally = plain(&roster, &[]);
    assert_eq!(missing(&roster, &tally), [1, 3, 4, 7, 15]);
    assert_eq!(tally.counts().handed, 0);
    assert_eq!(self::tally(&[], &[], &Settled::default()), Tally::default());
}

#[test]
fn one_to_ask_is_not_missing() {
    let roster = five();
    // A given name, a letter off, and a number alone.
    let tally = plain(&roster, &["하늘이꺼.hwp", "이바디.hwp", "4. 과제.hwp"]);
    assert_eq!(states(&tally), [Out, Ask, Ask, Out, Ask]);
    assert_eq!(tally.ask, [0, 1, 2]);
    assert_eq!(missing(&roster, &tally), [1, 7]);
    let counts = tally.counts();
    assert_eq!((counts.all, counts.handed, counts.ask), (5, 0, 3));
    // Work that is sure stays so beside it, and the other file is still to ask.
    let tally = plain(&roster, &["하늘이꺼.hwp", "김하늘.hwp"]);
    assert_eq!(tally.lines[4].state, In);
    assert_eq!(tally.lines[4].files, [1]);
    assert_eq!(tally.ask, [0]);
}

#[test]
fn both_of_two_names_are_to_ask() {
    let roster = five();
    let tally = plain(&roster, &["김하늘_내 친구 이바다.hwp"]);
    assert_eq!(states(&tally), [Out, Ask, Out, Out, Ask]);
    assert!(tally.lines.iter().all(|line| line.files.is_empty()));
}

#[test]
fn files_of_nobody_are_counted() {
    let roster = five();
    let tally = plain(&roster, &["제목 없음.hwp", "김하늘.hwp", "IMG_1234.HEIC"]);
    assert_eq!(tally.nobody, [0, 2]);
    assert_eq!(tally.counts().nobody, 2);
    assert_eq!(missing(&roster, &tally), [1, 3, 4, 7]);
}

#[test]
fn two_files_are_several_without_a_verdict() {
    let roster = five();
    let files = [
        "김하늘.hwp",
        "김하늘 (1).hwp",
        "15 김하늘 최종.hwp",
        "이바다.hwp",
    ];
    let tally = plain(&roster, &files);
    assert_eq!(tally.lines[4].state, Several(3));
    assert_eq!(tally.lines[4].files, [0, 1, 2]);
    let counts = tally.counts();
    assert_eq!((counts.handed, counts.several), (2, 1));
}

#[test]
fn a_group_hands_in_for_all_of_it() {
    let roster = five();
    let tally = plain(&roster, &["1모둠 김하늘 이바다 최솔.pptx", "최솔.hwp"]);
    assert_eq!(states(&tally), [Out, In, Several(2), Out, In]);
    let groups: Vec<bool> = tally.lines.iter().map(|line| line.in_group).collect();
    assert_eq!(groups, [false, true, true, false, true]);
    assert_eq!(tally.groups, [0]);
}

#[test]
fn nobody_of_a_row_is_called_missing_without_a_word() {
    let roster = five();
    for (file, out) in [
        ("김하늘, 한별발표.pptx", &[3, 4, 7][..]),
        ("김하늘과이바다.pptx", &[1, 4, 7]),
        ("15 김하늘과 이바다 발표.pptx", &[1, 4, 7]),
        ("1모둠 김하늘 민수 바다.pptx", &[1, 4]),
    ] {
        let tally = plain(&roster, &[file]);
        assert_eq!(missing(&roster, &tally), out, "{file}");
        assert_eq!(tally.ask, [0], "{file}");
    }
}

#[test]
fn pictures_of_a_class_hand_in_for_nobody() {
    let roster = five();
    let files = [1, 3, 4, 7, 15].map(|number| format!("3학년 2반_{number}.jpg"));
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let tally = plain(&roster, &files);
    assert_eq!(tally.counts().handed, 0);
    assert_eq!(states(&tally), [Ask; 5]);
}

#[test]
fn those_who_left_are_not_in_it() {
    let mut roster = five();
    roster.classes[0].pupils[3].left = true;
    let tally = plain(&roster, &["김민수.hwp", "한별.hwp"]);
    assert_eq!(tally.lines.len(), 4);
    assert_eq!(missing(&roster, &tally), [3, 4, 15]);
    // Whose it is is known, so it is not one that could be of those who are missing.
    assert_eq!(tally.nobody, NONE);
    assert_eq!(tally.elsewhere, [0]);
}

#[test]
fn a_file_of_another_class_is_no_open_question() {
    let mut roster = five();
    add(&mut roster, "3-3", 3, &[(2, "박서준")]);
    let classes: Vec<&Class> = roster.classes.iter().collect();
    let matcher = Matcher::new(&classes);
    let fits = ["박서준.hwp", "한별.hwp"].map(|name| matcher.file(name, None));
    let tally = tally(&classes[..1], &fits, &Settled::default());
    assert_eq!(tally.lines.len(), 5);
    assert_eq!(tally.elsewhere, [0]);
    assert!(tally.nobody.is_empty() && tally.ask.is_empty());
}

#[test]
fn a_pupil_left_out_is_not_missing() {
    let roster = five();
    let settled = Settled {
        excused: HashSet::from([who(&roster, 3), who(&roster, 15)]),
        ..Settled::default()
    };
    let tally = of(&roster, &["김하늘.hwp"], &settled);
    assert_eq!(tally.lines[1].state, State::Excused);
    // The work that is there all the same is not hidden.
    assert_eq!(tally.lines[4].state, State::Excused);
    assert_eq!(tally.lines[4].files, [0]);
    assert_eq!(missing(&roster, &tally), [1, 4, 7]);
    let counts = tally.counts();
    assert_eq!((counts.all, counts.handed), (3, 0));
}

#[test]
fn a_file_given_by_hand_leaves_the_rest() {
    let roster = five();
    let files = ["제목 없음.hwp", "하늘이꺼.hwp", "이바다.hwp", "문서1.hwp"];
    let settled = Settled {
        given: HashMap::from([
            (0, vec![who(&roster, 1)]),
            // Against what the name says: the person knows.
            (2, vec![who(&roster, 4), who(&roster, 7)]),
            // Nobody's for sure, and one that is not there any more.
            (3, Vec::new()),
            (9, vec![who(&roster, 15)]),
        ]),
        ..Settled::default()
    };
    let tally = of(&roster, &files, &settled);
    assert_eq!(states(&tally), [In, Out, In, In, Ask]);
    assert_eq!(tally.lines[0].files, [0]);
    assert!(tally.lines[2].in_group);
    assert_eq!(tally.ask, [1]);
    assert_eq!(tally.nobody, NONE);
    assert_eq!(tally.elsewhere, [3]);
    // The same pupil twice is one.
    let settled = Settled {
        given: HashMap::from([(0, vec![who(&roster, 1), who(&roster, 1)])]),
        ..Settled::default()
    };
    let tally = of(&roster, &files, &settled);
    assert_eq!(tally.lines[0].state, In);
    assert!(!tally.lines[0].in_group && tally.groups.is_empty());
}

#[test]
fn the_class_that_fits_most_is_chosen() {
    let mut roster = five();
    add(
        &mut roster,
        "3-3",
        3,
        &[(1, "박서준"), (2, "서유나"), (3, "이바다")],
    );
    let names = [
        "박서준.hwp",
        "서유나 독서록.hwp",
        "이바다.hwp",
        "김하늘.hwp",
    ];
    let [first, second] = [0, 1].map(|at| roster.classes[at].id);
    let chosen = |names: &[&str]| best_class(&roster.classes, names);
    assert_eq!(chosen(&names), Some(second));
    assert_eq!(chosen(&names[3..]), Some(first));
    // As many for both: the one that comes first.
    assert_eq!(chosen(&["이바다.hwp"]), Some(first));
    assert_eq!(chosen(&["30301.hwp", "이바다.hwp"]), Some(second));
    // A doubt is no reason to choose one.
    for none in [
        &["제목 없음.hwp"][..],
        &["1. 과제.hwp"],
        &["하늘이꺼.hwp"],
        &[],
    ] {
        assert_eq!(chosen(none), None, "{none:?}");
    }
    assert_eq!(best_class(&[], &names), None);
}

#[test]
fn the_class_of_the_same_names_goes_by_its_numbers() {
    let mut roster = class_of(&[(1, "이바다"), (2, "최솔")]);
    add(&mut roster, "3-3", 3, &[(5, "이바다"), (6, "최솔")]);
    let chosen = best_class(&roster.classes, &["5 이바다.hwp", "6 최솔.hwp"]);
    assert_eq!(chosen, Some(roster.classes[1].id));
}

#[test]
fn one_line_names_those_who_are_missing() {
    let mut roster = five();
    let tally = plain(&roster, &["김하늘.hwp", "1 한별.hwp", "이바디.hwp"]);
    // 이바다 is to ask, and not said to be missing.
    let line = copied(&roster, &tally, Copied::Line);
    assert_eq!(line, "4 최솔, 7 김민수");
    roster.classes[0].pupils[2].number = None;
    assert_eq!(copied(&roster, &tally, Copied::Line), "최솔, 7 김민수");
    assert_eq!(copied(&roster, &Tally::default(), Copied::Line), "");
}

#[test]
fn numbers_alone_hold_no_name() {
    let mut roster = five();
    let tally = plain(&roster, &["김하늘.hwp"]);
    let numbers = copied(&roster, &tally, Copied::Numbers);
    assert_eq!(numbers, "1, 3, 4, 7");
    // One without a number may not be left out in silence.
    roster.classes[0].pupils[2].number = None;
    assert_eq!(copied(&roster, &tally, Copied::Numbers), "1, 3, ?, 7");
}

#[test]
fn the_column_keeps_empty_places() {
    let roster = class_of(&[(1, "한별"), (3, "이바다")]);
    let tally = plain(&roster, &["이바다.hwp"]);
    assert_eq!(copied(&roster, &tally, Copied::Column), "X\n\nO");

    let mut roster = five();
    roster.classes[0].pupils[3].left = true;
    let settled = Settled {
        excused: HashSet::from([who(&roster, 1)]),
        ..Settled::default()
    };
    let files = ["이바다.hwp", "이바다 (1).hwp", "하늘이꺼.hwp"];
    let tally = of(&roster, &files, &settled);
    let column = copied(&roster, &tally, Copied::Column);
    // 1 is left out, 7 has left, and nobody has the numbers between.
    let rows = [
        "", "", "O", "X", "", "", "", "", "", "", "", "", "", "", "?",
    ];
    assert_eq!(column.split('\n').collect::<Vec<_>>(), rows);
}

#[test]
fn a_gap_that_no_list_has_makes_no_rows() {
    // The girls of some schools have the numbers from 51.
    let roster = class_of(&[
        (1, "한별"),
        (2, "이바다"),
        (51, "최솔"),
        (53, "서유나"),
        (0, "김민수"),
    ]);
    let tally = plain(&roster, &["최솔.hwp", "김민수.hwp"]);
    let column = copied(&roster, &tally, Copied::Column);
    assert_eq!(column, "X\nX\nO\n\nX\nO");
}

#[test]
fn several_classes_are_told_apart() {
    let mut roster = class_of(&[(1, "한별"), (2, "이바다")]);
    add(&mut roster, "3-3", 3, &[(1, "최솔"), (2, "김민수")]);
    add(&mut roster, "3-4", 4, &[(1, "서유나")]);
    let tally = plain(&roster, &["한별.hwp", "서유나.hwp"]);
    let copied = |what| copied(&roster, &tally, what);
    assert_eq!(copied(Copied::Line), "3-2: 2 이바다\n3-3: 1 최솔, 2 김민수");
    assert_eq!(copied(Copied::Numbers), "3-2: 2\n3-3: 1, 2");
    assert_eq!(copied(Copied::Column), "3-2\nO\nX\n3-3\nX\nX\n3-4\nO");
}

#[test]
fn a_reason_by_hand_is_as_good_as_the_others() {
    let roster = five();
    let given = Fit::Sure {
        who: vec![who(&roster, 1)],
        why: Why::Given,
    };
    let classes: Vec<&Class> = roster.classes.iter().collect();
    let tally = tally(&classes, &[given], &Settled::default());
    assert_eq!(tally.lines[0].state, In);
}
