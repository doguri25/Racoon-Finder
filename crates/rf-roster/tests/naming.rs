//! New names of files, and the folders of a class. All names and numbers are invented.

use proptest::prelude::*;
use rf_roster::matching::{Fit, Matcher};
use rf_roster::naming::{FolderForm, Form, Gap, Order, folder_names, new_names};
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::tally::{Settled, Tally, tally};
use rf_roster::{Class, Roster};

fn roster_of(pupils: &[(u16, &str)]) -> Roster {
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        number: Some(*number).filter(|number| *number > 0),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    let mut roster = Roster::default();
    let added = roster.add(Draft {
        name: "3-2".to_owned(),
        grade: Some(3),
        room: Some(2),
        pupils: pupils.collect(),
    });
    added.expect("room for a class");
    roster
}

fn five() -> Roster {
    roster_of(&[
        (1, "한별"),
        (3, "이바다"),
        (7, "김민수"),
        (15, "김하늘"),
        (16, "이수"),
    ])
}

const SPACED: Form = Form {
    order: Order::NumberNameTask,
    gap: Gap::Space,
};
const LINED: Form = Form {
    order: Order::NumberNameTask,
    gap: Gap::Underscore,
};
const TASK_FIRST: Form = Form {
    order: Order::TaskNumberName,
    gap: Gap::Space,
};

fn tally_of(roster: &Roster, files: &[&str]) -> Tally {
    let classes: Vec<&Class> = roster.classes.iter().collect();
    let matcher = Matcher::new(&classes);
    let fits: Vec<Fit> = files.iter().map(|name| matcher.file(name, None)).collect();
    tally(&classes, &fits, &Settled::default())
}

fn named(roster: &Roster, files: &[&str], form: Form, task: &str) -> Vec<Option<String>> {
    new_names(files, &tally_of(roster, files), roster, form, task)
}

fn some(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|name| Some((*name).to_owned())).collect()
}

#[test]
fn names_are_made_alike_and_keep_their_endings() {
    let roster = five();
    let files = [
        "15 김하늘.hwp",
        "독서록이바다.HWPX",
        "한별.tar.gz",
        "김민수",
        "16_이수.hwp.pdf",
    ];
    let expected = some(&[
        "15 김하늘 독서록.hwp",
        "03 이바다 독서록.HWPX",
        "01 한별 독서록.tar.gz",
        "07 김민수 독서록",
        "16 이수 독서록.pdf",
    ]);
    assert_eq!(named(&roster, &files, SPACED, "독서록"), expected);
    let expected = some(&["15_김하늘_나의 책.hwp", "03_이바다_나의 책.HWPX"]);
    assert_eq!(named(&roster, &files[..2], LINED, " 나의 책 "), expected);
    let expected = some(&["독서록 15 김하늘.hwp", "독서록 03 이바다.HWPX"]);
    assert_eq!(named(&roster, &files[..2], TASK_FIRST, "독서록"), expected);
}

#[test]
fn a_name_that_is_right_already_stays() {
    let roster = five();
    let files = ["15 김하늘 독서록.hwp", "03  이바다 독서록.hwp"];
    let expected = [None, Some("03 이바다 독서록.hwp".to_owned())];
    assert_eq!(named(&roster, &files, SPACED, "독서록"), expected);
    // On a Mac the same name has its letters split. That is no other name.
    let split = "15 \u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af}.hwp";
    assert_eq!(named(&roster, &[split], SPACED, ""), [None]);
}

#[test]
fn several_of_one_pupil_get_numbers() {
    let roster = five();
    let files = [
        "김하늘.hwp",
        "이바다.hwp",
        "김하늘 최종.jpg",
        "15 김하늘.hwp",
    ];
    let expected = some(&[
        "15 김하늘 독서록 1.hwp",
        "03 이바다 독서록.hwp",
        "15 김하늘 독서록 2.jpg",
        "15 김하늘 독서록 3.hwp",
    ]);
    assert_eq!(named(&roster, &files, SPACED, "독서록"), expected);
    let expected = some(&[
        "15_김하늘_독서록_1.hwp",
        "03_이바다_독서록.hwp",
        "15_김하늘_독서록_2.jpg",
        "15_김하늘_독서록_3.hwp",
    ]);
    assert_eq!(named(&roster, &files, LINED, "독서록"), expected);
}

#[test]
fn the_parts_of_one_archive_stay_together() {
    let roster = five();
    for files in [
        ["김하늘.zip.001", "김하늘.zip.002"],
        ["김하늘.7z.001", "김하늘.7z.002"],
        ["김하늘.part1.rar", "김하늘.part2.rar"],
        ["김하늘.part01.RAR", "김하늘.part02.RAR"],
        ["김하늘.z01", "김하늘.zip"],
        ["김하늘.rar", "김하늘.r00"],
        ["김하늘.tar.gz.001", "김하늘.tar.gz.002"],
    ] {
        let endings = files.map(|file| file.strip_prefix("김하늘").expect("the name"));
        let alone = endings.map(|ending| Some(format!("15 김하늘 독서록{ending}")));
        assert_eq!(named(&roster, &files, SPACED, "독서록"), alone);
        // They are one of several works, and have one number.
        let more = ["김하늘 표지.hwp", files[0], files[1], "김하늘 끝.hwp"];
        let [first, second] = endings;
        let expected = [
            "15 김하늘 독서록 1.hwp".to_owned(),
            format!("15 김하늘 독서록 2{first}"),
            format!("15 김하늘 독서록 2{second}"),
            "15 김하늘 독서록 3.hwp".to_owned(),
        ];
        let once = named(&roster, &more, SPACED, "독서록");
        assert_eq!(once, expected.clone().map(Some));
        let again = expected.each_ref().map(String::as_str);
        let again = named(&roster, &again, SPACED, "독서록");
        assert_eq!(again, [const { None }; 4]);
    }
    // The same archive from two folders is there twice, and its parts are not mixed.
    let files = [
        "김하늘.zip.001",
        "김하늘.zip.002",
        "김하늘.zip.001",
        "김하늘.zip.002",
    ];
    let expected = some(&[
        "15 김하늘 독서록 1.zip.001",
        "15 김하늘 독서록 1.zip.002",
        "15 김하늘 독서록 2.zip.001",
        "15 김하늘 독서록 2.zip.002",
    ]);
    assert_eq!(named(&roster, &files, SPACED, "독서록"), expected);
    // Two works that only look alike are no parts.
    let expected = some(&["15 김하늘 독서록 1.zip", "15 김하늘 독서록 2.7z"]);
    let files = ["김하늘.zip", "김하늘.7z"];
    assert_eq!(named(&roster, &files, SPACED, "독서록"), expected);
}

#[test]
fn a_second_time_changes_nothing() {
    let roster = five();
    for form in [SPACED, LINED, TASK_FIRST] {
        let files = ["김하늘 b.hwp", "김하늘 a.hwp", "이바다.hwp", "3 이바다.jpg"];
        let once = named(&roster, &files, form, "독서록");
        let once: Vec<String> = once.into_iter().map(|name| name.expect("a name")).collect();
        // The list may come in another order then.
        let again: Vec<&str> = once.iter().rev().map(String::as_str).collect();
        assert_eq!(named(&roster, &again, form, "독서록"), [const { None }; 4]);
        // One more file gets the next number, and the others keep theirs.
        let mut more = vec!["김하늘 new.hwp"];
        more.extend(again);
        let names = named(&roster, &more, form, "독서록");
        assert!(names[0].as_deref().is_some_and(|name| name.contains('3')));
        assert!(names[1..].iter().all(Option::is_none));
    }
}

#[test]
fn those_to_ask_and_groups_keep_their_names() {
    let roster = five();
    let files = [
        "하늘이꺼.hwp",
        "김하늘, 이바다 발표.pptx",
        "제목 없음.hwp",
        "30515.hwp",
        "김하늘.hwp",
    ];
    let names = named(&roster, &files, SPACED, "독서록");
    assert!(names[..4].iter().all(Option::is_none));
    assert_eq!(names[4].as_deref(), Some("15 김하늘 독서록.hwp"));
}

#[test]
fn numbers_are_as_wide_as_the_largest() {
    let roster = roster_of(&[(1, "한별"), (3, "이바다")]);
    let names = named(&roster, &["이바다.hwp"], SPACED, "");
    assert_eq!(names, some(&["03 이바다.hwp"]));
    let roster = roster_of(&[(1, "한별"), (3, "이바다"), (120, "김하늘")]);
    let names = named(&roster, &["이바다.hwp"], SPACED, "");
    assert_eq!(names, some(&["003 이바다.hwp"]));
    let folders = folder_names(&roster.classes[0], FolderForm::Number(Gap::Space), &[]);
    let folders: Vec<_> = folders.into_iter().map(|(_, name)| name).collect();
    assert_eq!(folders, some(&["001 한별", "003 이바다", "120 김하늘"]));
}

#[test]
fn no_number_leaves_no_gap() {
    let roster = roster_of(&[(0, "이바다"), (2, "김하늘")]);
    for (form, task, expected) in [
        (SPACED, "독서록", "이바다 독서록.hwp"),
        (LINED, "독서록", "이바다_독서록.hwp"),
        (TASK_FIRST, "독서록", "독서록 이바다.hwp"),
        (TASK_FIRST, " ", "이바다.hwp"),
    ] {
        let names = named(&roster, &["이바다 숙제.hwp"], form, task);
        assert_eq!(names, some(&[expected]));
    }
    let folders = folder_names(&roster.classes[0], FolderForm::Number(Gap::Underscore), &[]);
    let folders: Vec<_> = folders.into_iter().map(|(_, name)| name).collect();
    assert_eq!(folders, some(&["02_김하늘", "이바다"]));
}

#[test]
fn two_pupils_never_get_one_name() {
    let roster = roster_of(&[(0, "이바다"), (0, "이바다"), (3, "김하늘"), (4, "김하늘")]);
    let files = ["a.hwp", "b.hwp"];
    let class = &roster.classes[0];
    let owners = class.pupils.iter().skip(2).map(|pupil| {
        let who = rf_roster::Who {
            class: class.id,
            pupil: pupil.id,
        };
        vec![who]
    });
    let settled = Settled {
        given: owners.enumerate().collect(),
        ..Settled::default()
    };
    let tally = tally(&[class], &[Fit::Nobody, Fit::Nobody], &settled);
    let names = new_names(&files, &tally, &roster, SPACED, "독서록");
    assert_eq!(names, some(&["이바다 독서록 1.hwp", "이바다 독서록 2.hwp"]));
    let of = |form, there: &[&str]| -> Vec<Option<String>> {
        let folders = folder_names(class, form, there).into_iter();
        folders.map(|(_, name)| name).collect()
    };
    assert_eq!(
        of(FolderForm::Name, &[]),
        some(&["03 김하늘", "04 김하늘", "이바다 1", "이바다 2"])
    );
    // A folder that either of them could have is nobody's, and is not made a second time.
    assert_eq!(
        of(FolderForm::Name, &["김하늘", "이바다 1"]),
        [
            Some("03 김하늘".to_owned()),
            Some("04 김하늘".to_owned()),
            None,
            Some("이바다 2".to_owned())
        ]
    );
}

#[test]
fn a_name_that_another_file_keeps_is_not_taken() {
    let roster = five();
    let class = &roster.classes[0];
    let who = |at: usize| rf_roster::Who {
        class: class.id,
        pupil: class.pupils[at].id,
    };
    // A person said that the first file is of two, so that it keeps its name.
    let files = ["15 김하늘 독서록.HWP", "김하늘.hwp", "김하늘.jpg"];
    let settled = Settled {
        given: [(0, vec![who(3), who(1)])].into(),
        ..Settled::default()
    };
    let matcher = Matcher::new(&[class]);
    let named = |files: &[&str]| {
        let fits: Vec<Fit> = files.iter().map(|name| matcher.file(name, None)).collect();
        let tally = tally(&[class], &fits, &settled);
        new_names(files, &tally, &roster, SPACED, "독서록")
    };
    let numbered = ["15 김하늘 독서록 1.hwp", "15 김하늘 독서록 2.jpg"];
    let names = named(&files);
    assert_eq!(names[0], None);
    assert_eq!(names[1..], some(&numbered));
    assert_eq!(named(&[files[0], numbered[0]]), [None, None]);
    // And where the number is taken, the next one.
    let names = named(&["15 김하늘 독서록 1.hwp", "김하늘.hwp", "15 김하늘.hwp"]);
    let expected = some(&["15 김하늘 독서록 2.hwp", "15 김하늘 독서록 3.hwp"]);
    assert_eq!(names[1..], expected);
}

#[test]
fn large_and_small_letters_make_no_other_name() {
    let roster = roster_of(&[(0, "Anna Kim"), (0, "ANNA KIM")]);
    let class = &roster.classes[0];
    let given = class.pupils.iter().map(|pupil| {
        let who = rf_roster::Who {
            class: class.id,
            pupil: pupil.id,
        };
        vec![who]
    });
    let settled = Settled {
        given: given.enumerate().collect(),
        ..Settled::default()
    };
    let tally = tally(&[class], &[Fit::Nobody, Fit::Nobody], &settled);
    let names = new_names(&["a.hwp", "b.hwp"], &tally, &roster, SPACED, "");
    assert_eq!(names, some(&["Anna Kim 1.hwp", "ANNA KIM 2.hwp"]));
}

#[test]
fn a_folder_in_another_form_is_the_same_pupils() {
    let mut roster = five();
    roster.classes[0].pupils[2].left = true;
    let class = &roster.classes[0];
    let of = |form, there: &[&str]| -> Vec<Option<String>> {
        let folders = folder_names(class, form, there).into_iter();
        folders.map(|(_, name)| name).collect()
    };
    // 김민수 has left.
    let all = ["01 한별", "03 이바다", "15 김하늘", "16 이수"];
    assert_eq!(of(FolderForm::Number(Gap::Space), &[]), some(&all));
    let split = "\u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af}";
    for there in [
        "15 김하늘",
        "15_김하늘",
        "015 김하늘",
        "15.김하늘",
        "15번 김하늘",
        "15번김하늘",
        "(15) 김하늘",
        "김하늘",
        "김 하늘",
        "김하늘 15",
        "김하늘(15)",
        "3-2-15 김하늘",
        "30215 김하늘",
        "3215 김하늘",
        "3학년 2반 15번 김하늘",
        "3학년 2반 김하늘",
        split,
    ] {
        for form in [
            FolderForm::Number(Gap::Space),
            FolderForm::Number(Gap::Underscore),
            FolderForm::Name,
        ] {
            let made = of(form, &["독서록", there]);
            let shown = there.escape_unicode();
            assert_eq!(made[2], None, "{shown}");
            assert!([0, 1, 3].iter().all(|at| made[*at].is_some()), "{shown}");
        }
    }
    // A folder of another thing, or of another pupil of that name, is none.
    for there in [
        "김하늘 과제",
        "김하늘 이바다",
        "3 김하늘",
        "30515 김하늘",
        "김하늘꺼",
        "15",
        "하늘",
        "김하늘 (2)",
    ] {
        let made = of(FolderForm::Number(Gap::Space), &[there]);
        assert_eq!(made, some(&all), "{there}");
    }
    // A name that is a word too is a name when a folder has it alone.
    assert_eq!(of(FolderForm::Name, &["이수"])[3], None);
}

#[test]
fn a_made_folder_is_known_again() {
    // Some of these names are words as well.
    let roster = roster_of(&[
        (1, "한별"),
        (2, "이수"),
        (3, "정의"),
        (4, "정다운"),
        (5, "김정호"),
        (6, "이슬비"),
        (7, "남궁하늘"),
        (8, "응우옌 티 하늘"),
        (9, "이바다"),
        (10, "이바다"),
        (0, "김하늘"),
        (0, "지혜"),
    ]);
    let class = &roster.classes[0];
    let matcher = Matcher::new(&[class]);
    for form in [
        FolderForm::Number(Gap::Space),
        FolderForm::Number(Gap::Underscore),
        FolderForm::Name,
    ] {
        for (pupil, name) in folder_names(class, form, &[]) {
            let name = name.expect("a folder to make");
            let who = matcher.folder(&name).map(|who| who.pupil);
            assert_eq!(who, Some(pupil), "{name}");
        }
    }
    // And in the other forms that are taken for the folder of a pupil.
    for there in [
        "정다운 4",
        "(4) 정다운",
        "4번 정다운",
        "3-2-4 정다운",
        "정 다운",
    ] {
        let names = folder_names(class, FolderForm::Name, &[there]);
        assert_eq!(names[3].1, None, "{there}");
        let who = matcher.folder(there).map(|who| who.pupil);
        assert_eq!(who, Some(names[3].0), "{there}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// The names made here say whose the file is, whatever it was called before.
    #[test]
    fn a_made_name_is_known_again(
        nth in 0..5_usize,
        form in prop::sample::select(vec![SPACED, LINED, TASK_FIRST]),
        task in prop::sample::select(vec!["독서록", "과제 2", "3월 일기", "", "수행평가", "1단원", "나의 꿈 발표"]),
    ) {
        let roster = five();
        let pupil = &roster.classes[0].pupils[nth];
        let number = pupil.number.expect("a number");
        let files = [format!("{number} {}.hwp", pupil.name), format!("{number}번 {}.jpg", pupil.name)];
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        for count in 1..=2 {
            let names = named(&roster, &files[..count], form, task);
            let names: Vec<String> = files.iter().zip(names)
                .map(|(old, new)| new.unwrap_or_else(|| (*old).to_owned())).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let tally = tally_of(&roster, &names);
            prop_assert_eq!(tally.lines[nth].files.len(), count, "{:?}", names);
        }
    }

    #[test]
    fn no_folder_name_makes_it_fail(there in prop::collection::vec("\\PC{0,16}", 0..4)) {
        let roster = five();
        let there: Vec<&str> = there.iter().map(String::as_str).collect();
        for form in [FolderForm::Number(Gap::Space), FolderForm::Name] {
            prop_assert_eq!(folder_names(&roster.classes[0], form, &there).len(), 5);
        }
    }
}
