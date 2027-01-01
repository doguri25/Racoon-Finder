//! Which pupil a file belongs to, by its name alone. All names and numbers are invented.
//!
//! Two answers hurt and are looked for from both sides: a pupil who is told to have handed in and did
//! not, and one who is told to be missing and did. So every doubtful name must ask.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use proptest::prelude::*;
use rf_roster::matching::{Fit, Matcher, Why, is_no_work};
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::tally::{Settled, best_class, tally};
use rf_roster::{Class, ClassId, Roster, Who, key};

/// Names of nobody. The number of each is its place, from 1.
const NAMES: [&str; 27] = [
    "한별",
    "이바다",
    "최솔",
    "남궁하늘",
    "김민수",
    "고은채",
    "이수",
    "정예린",
    "윤도현",
    "임하람",
    "박서준",
    "서유나",
    "정의",
    "박가람",
    "김하늘",
    "윤슬기",
    "서누리",
    "조은결",
    "오다온",
    "신예슬",
    "이사랑",
    "정다운",
    "한가온",
    "문보라",
    "배나루",
    "김정호",
    "장다래",
];

fn draft(grade: u8, room: u8, pupils: &[(u16, &str)]) -> Draft {
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        // 0 for one who has none.
        number: Some(*number).filter(|number| *number > 0),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    Draft {
        name: format!("{grade}-{room}"),
        grade: Some(grade).filter(|grade| *grade > 0),
        room: Some(room).filter(|room| *room > 0),
        pupils: pupils.collect(),
    }
}

/// A class: its grade, its room, and the numbers and names of its pupils.
type Given<'a> = (u8, u8, &'a [(u16, &'a str)]);

fn roster_of(classes: &[Given<'_>]) -> Roster {
    let mut roster = Roster::default();
    for (grade, room, pupils) in classes {
        let added = roster.add(draft(*grade, *room, pupils));
        added.expect("room for a class");
    }
    roster
}

/// The class 3-2 with all of [`NAMES`].
fn roster() -> Roster {
    let pupils: Vec<(u16, &str)> = (1..).zip(NAMES).collect();
    roster_of(&[(3, 2, &pupils)])
}

/// A class 3-2 with these pupils alone.
fn small(pupils: &[(u16, &str)]) -> Roster {
    roster_of(&[(3, 2, pupils)])
}

/// A [`Fit`] with names, so that a test that fails says something.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Got {
    Sure(Vec<String>, &'static str),
    Ask(Vec<String>, &'static str),
    Nobody,
}

fn word(why: Why) -> &'static str {
    match why {
        Why::Name => "name",
        Why::SchoolNumber => "school number",
        Why::Folder => "folder",
        Why::Given => "by hand",
        Why::OtherNumber(_) => "other number",
        Why::OtherClass => "other class",
        Why::SameName => "same name",
        Why::NumberOnly => "number only",
        Why::GivenNameOnly => "given name only",
        Why::OneLetter => "one letter",
        Why::FolderDiffers => "folder differs",
        Why::InAWord => "in a word",
        Why::About => "about",
        Why::TwoNames => "two names",
    }
}

/// The number and the name of each.
fn named(roster: &Roster, who: &[Who]) -> Vec<String> {
    let pupils = who.iter().map(|who| roster.get(*who).expect("a pupil"));
    pupils
        .map(|pupil| match pupil.number {
            Some(number) => format!("{number} {}", pupil.name),
            None => pupil.name.clone(),
        })
        .collect()
}

fn matcher(roster: &Roster) -> Matcher {
    let classes: Vec<&Class> = roster.classes.iter().collect();
    Matcher::new(&classes)
}

fn got(roster: &Roster, fit: &Fit) -> Got {
    match fit {
        Fit::Sure { who, why } => Got::Sure(named(roster, who), word(*why)),
        Fit::Ask { who, why } => Got::Ask(named(roster, who), word(*why)),
        Fit::Nobody => Got::Nobody,
    }
}

fn of(roster: &Roster, name: &str) -> Got {
    got(roster, &matcher(roster).file(name, None))
}

fn within(roster: &Roster, folder: &str, name: &str) -> Got {
    got(roster, &matcher(roster).file(name, Some(folder)))
}

fn sure(who: &[&str]) -> Got {
    Got::Sure(who.iter().map(|who| (*who).to_owned()).collect(), "name")
}

fn ask(who: &[&str], why: &'static str) -> Got {
    Got::Ask(who.iter().map(|who| (*who).to_owned()).collect(), why)
}

#[test]
fn each_usual_form_is_sure() {
    let roster = roster();
    for name in [
        "15 김하늘.hwp",
        "15번 김하늘.hwp",
        "15번김하늘.hwpx",
        "15 번 김하늘.hwpx",
        "15김하늘.hwp",
        "15.김하늘.hwp",
        "15. 김하늘.hwp",
        "15_김하늘.hwp",
        "15-김하늘.hwp",
        "(15)김하늘.hwp",
        "[15] 김하늘.hwp",
        "015 김하늘.hwp",
        "3-2-15 김하늘.hwp",
        "3_2_15_김하늘.hwp",
        "3-2 15 김하늘.hwp",
        "3-2반 15번 김하늘.hwp",
        "3학년 2반 15번 김하늘.hwp",
        "3학년2반15번김하늘.hwp",
        "3학년 2반 김하늘.hwp",
        "3 학년 2 반 15 번 김하늘.hwp",
        "2반 15번 김하늘.hwp",
        "3-2 김하늘.hwp",
        "3215 김하늘.hwp",
        "30215 김하늘.hwp",
        "30215김하늘.hwp",
        "김하늘 30215.hwp",
        "김하늘.hwpx",
        "김하늘 15.hwp",
        "김하늘 15번.hwp",
        "김하늘",
        "독서감상문(김하늘).hwp",
        "독서감상문_김하늘.hwp",
        "독서감상문 - 김하늘.docx",
        "[국어]독후감-김하늘.hwp",
        "김하늘 - 과제.pptx",
        "김하늘(학생).docx",
        "김하늘 최종 진짜최종.hwp",
        "김하늘.hwp.pdf",
        "김하늘 (1).hwp",
        "김하늘 - 복사본 (2).hwp",
        "１５　김하늘.hwp",
        "+15~김하늘!!.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
}

#[test]
fn letters_around_a_name_of_three_do_not_matter() {
    let roster = roster();
    for (name, who) in [
        ("김하늘독서록.hwp", "15 김하늘"),
        ("18조은결독서록.hwp", "18 조은결"),
        ("정예린의 독서록.hwp", "8 정예린"),
        ("윤도현숙제.hwp", "9 윤도현"),
        ("임하람꺼.hwp", "10 임하람"),
        ("독서록 박서준이 씀.hwp", "11 박서준"),
        ("독서록서유나.hwp", "12 서유나"),
        ("남궁하늘꺼.hwp", "4 남궁하늘"),
        ("국어숙제김하늘최종.hwp", "15 김하늘"),
        ("독서록이바다.hwp", "2 이바다"),
        ("3모둠이바다.hwp", "2 이바다"),
    ] {
        assert_eq!(of(&roster, name), sure(&[who]), "{name}");
    }
}

#[test]
fn split_letters_fit_too() {
    let roster = roster();
    let split = "15 \u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af}.hwp";
    assert_eq!(of(&roster, split), sure(&["15 김하늘"]));
    // And with what nobody sees in between.
    for name in [
        "김\u{200b}하늘.hwp",
        "\u{feff}김하늘.hwp",
        "김\u{ad}하\u{2060}늘.hwp",
    ] {
        let shown = name.escape_unicode();
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{shown}");
    }
}

#[test]
fn another_pupils_number_asks_and_the_name_leads() {
    let roster = roster();
    for name in [
        "2 김하늘.hwp",
        "2번 김하늘.hwp",
        "(2)김하늘.hwp",
        "02_김하늘_독서록.hwp",
        "3-2-2 김하늘.hwp",
        "30202 김하늘.hwp",
        "3202 김하늘.hwp",
        "3학년 2반 2번 김하늘.hwp",
        "김하늘 2번.hwp",
        "2번 독서록 김하늘.hwp",
        "30202 독서록 김하늘.hwp",
    ] {
        let expected = ask(&["15 김하늘", "2 이바다"], "other number");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    let fit = matcher(&roster).file("2 김하늘.hwp", None);
    assert!(matches!(
        fit,
        Fit::Ask {
            why: Why::OtherNumber(2),
            ..
        }
    ));
    // A number that nobody has may be that of a pupil of the same name in another class.
    assert_eq!(
        of(&roster, "45 김하늘.hwp"),
        ask(&["15 김하늘"], "other number")
    );
    // Without a number in the list nothing is against the name, but that somebody else has it.
    let roster = small(&[(0, "김하늘"), (2, "이바다")]);
    assert_eq!(of(&roster, "15 김하늘.hwp"), sure(&["김하늘"]));
    assert_eq!(
        of(&roster, "2 김하늘.hwp"),
        ask(&["김하늘", "2 이바다"], "other number")
    );
}

#[test]
fn a_number_that_counts_something_else_is_no_other_pupils() {
    let roster = roster();
    for name in [
        // Parts of one work, and copies.
        "김하늘_2.jpg",
        "김하늘 2.hwp",
        "김하늘2.hwp",
        "김하늘(2).hwp",
        // The number of a task, of a picture, of a version.
        "과제2_김하늘.hwp",
        "과제 2 김하늘.hwp",
        "수행평가 2 김하늘.hwp",
        "2. 독서록 김하늘.hwp",
        "2번 문제 김하늘.hwp",
        "2번문제_김하늘.hwp",
        "IMG_2 김하늘.jpg",
        "사진 2 김하늘.jpg",
        "v2 김하늘.hwp",
        "ver.2 김하늘.hwp",
        // A term, a month, a week, a chapter, a lesson, a group.
        "2학기 김하늘.hwp",
        "3학년 2학기 김하늘.hwp",
        "2월 김하늘 일기.hwp",
        "2주차_김하늘.hwp",
        "2단원 김하늘.hwp",
        "2차시 김하늘.hwp",
        "제2회 김하늘.hwp",
        "2모둠 김하늘.hwp",
        "2조 김하늘.hwp",
        "2쪽 김하늘.hwp",
        "3학년 김하늘.hwp",
        "2027 김하늘.hwp",
        "2027학년도 김하늘.hwp",
        // A day, or grade and room.
        "3-2 김하늘.hwp",
        "3.2. 김하늘.hwp",
        "3월 2일 김하늘.hwp",
        "3월2일김하늘.hwp",
        "0302 김하늘.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
}

#[test]
fn a_date_is_no_number() {
    let roster = roster();
    for name in [
        "20270302_김하늘.hwp",
        "270302_김하늘.hwp",
        "2027-03-02 김하늘.hwp",
        "2027.3.2. 김하늘.hwp",
        "2027_03_02_김하늘.hwp",
        "2027 03 02 김하늘.hwp",
        "27-3-2 김하늘.hwp",
        "27.03.02.김하늘.hwp",
        "2027년 3월 2일 김하늘.hwp",
        "2027-03 김하늘.hwp",
        "KakaoTalk_20270302_101112345 김하늘.jpg",
        "20270302_101102_김하늘.jpg",
        "김하늘_20270302.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
    // The number behind a date counts all the same.
    for name in ["20270302_15_이수독서록.hwp", "2027-03-02 15 이수독서록.hwp"] {
        let expected = ask(&["7 이수", "15 김하늘"], "other number");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    assert_eq!(of(&roster, "20270302_7_이수독서록.hwp"), sure(&["7 이수"]));
    // And a date alone is nobody's.
    for name in [
        "20270302.hwp",
        "270302.hwp",
        "2027-03-02.hwp",
        "2027.3.2.hwp",
        "27-3-2.hwp",
        "3월 2일.hwp",
        "3월 2일 일기.hwp",
        "0302.hwp",
        "3.2.hwp",
        "20270302_101102.jpg",
        "2027.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
}

#[test]
fn two_of_one_name_ask_and_the_number_settles() {
    let roster = small(&[(3, "김하늘"), (5, "이바다"), (15, "김하늘")]);
    let both = ask(&["3 김하늘", "15 김하늘"], "same name");
    for name in [
        "김하늘.hwp",
        "독서록 김하늘.hwp",
        "3학년 2반 김하늘.hwp",
        // What may be the third picture, the third task or the third of a month is no number of a pupil.
        "김하늘_3.jpg",
        "김하늘 (3).jpg",
        "김하늘3.hwp",
        "과제 3 김하늘.hwp",
        "과제3 김하늘.hwp",
        "3. 독서록 김하늘.hwp",
        "3월 15일 김하늘.hwp",
        "3.15 김하늘.hwp",
        "3-15 김하늘.hwp",
        "3_15_김하늘.hwp",
        "0315 김하늘.hwp",
        "20270315_김하늘.hwp",
        "3차시 김하늘.hwp",
    ] {
        assert_eq!(of(&roster, name), both, "{name}");
    }
    for name in [
        "15 김하늘.hwp",
        "15김하늘.hwp",
        "15번 김하늘.hwp",
        "3-2-15 김하늘.hwp",
        "30215 김하늘.hwp",
        "30215 독서록 김하늘.hwp",
        "3215 김하늘.hwp",
        "3학년 2반 15번 독서록 김하늘.hwp",
        "15번 독서록 김하늘.hwp",
        "김하늘 15번.hwp",
        "국어 15 김하늘.hwp",
        "과제 2 15 김하늘.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
    assert_eq!(of(&roster, "3 김하늘.hwp"), sure(&["3 김하늘"]));
    assert_eq!(
        of(&roster, "5 김하늘.hwp"),
        ask(&["3 김하늘", "15 김하늘", "5 이바다"], "other number")
    );
    // One who is named beside another is no clearer there.
    assert_eq!(
        of(&roster, "김하늘, 이바다 발표.hwp"),
        ask(&["3 김하늘", "15 김하늘", "5 이바다"], "same name")
    );
}

#[test]
fn the_number_of_a_task_does_not_tell_two_of_one_name_apart() {
    let one = small(&[(3, "김하늘"), (5, "이바다"), (15, "김하늘")]);
    let two = roster_of(&[
        (3, 1, &[(3, "김하늘"), (5, "이바다")]),
        (3, 2, &[(15, "김하늘")]),
    ]);
    for roster in [one, two] {
        // Number 15 hands in the third task. Whose number it may be stands first, and no more.
        for name in [
            "과제 03 김하늘.hwp",
            "과제03_김하늘.hwp",
            "독서록 03 김하늘.hwp",
            "사진 03 김하늘.jpg",
        ] {
            let expected = ask(&["3 김하늘", "15 김하늘"], "same name");
            assert_eq!(of(&roster, name), expected, "{name}");
        }
        for name in [
            "과제 15 김하늘.hwp",
            "독서록 15 김하늘.hwp",
            "사진 15 김하늘.jpg",
        ] {
            let expected = ask(&["15 김하늘", "3 김하늘"], "same name");
            assert_eq!(of(&roster, name), expected, "{name}");
        }
        // What a camera or a program counts is nobody's.
        for name in ["IMG_15 김하늘.jpg", "v03 김하늘.hwp", "v15 김하늘.hwp"] {
            let expected = ask(&["3 김하늘", "15 김하늘"], "same name");
            assert_eq!(of(&roster, name), expected, "{name}");
        }
        assert_eq!(of(&roster, "독서록 05 이바다.hwp"), sure(&["5 이바다"]));
    }
}

#[test]
fn a_mark_of_the_list_tells_two_of_one_name_apart() {
    let roster = small(&[(3, "김하늘A"), (5, "이바다"), (15, "김하늘 B")]);
    assert_eq!(of(&roster, "김하늘A 독서록.hwp"), sure(&["3 김하늘A"]));
    assert_eq!(of(&roster, "김하늘b.hwp"), sure(&["15 김하늘 B"]));
    assert_eq!(of(&roster, "15 김하늘.hwp"), sure(&["15 김하늘 B"]));
    for name in ["김하늘.hwp", "김하늘 best.hwp", "김하늘abc.hwp"] {
        let both = ask(&["3 김하늘A", "15 김하늘 B"], "same name");
        assert_eq!(of(&roster, name), both, "{name}");
    }
}

#[test]
fn one_name_in_two_classes_goes_by_the_class() {
    let roster = roster_of(&[
        (3, 1, &[(4, "이바다"), (15, "김하늘")]),
        (3, 2, &[(7, "김하늘"), (9, "최솔")]),
    ]);
    for name in [
        "3학년 2반 김하늘.hwp",
        "2반 김하늘.hwp",
        "3-2-7 김하늘.hwp",
        "30207 김하늘.hwp",
        "7 김하늘.hwp",
        "3학년 2반 7번 김하늘.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["7 김하늘"]), "{name}");
    }
    for name in ["김하늘.hwp", "3-2 김하늘.hwp", "3학년 2학기 김하늘.hwp"] {
        let both = ask(&["15 김하늘", "7 김하늘"], "same name");
        assert_eq!(of(&roster, name), both, "{name}");
    }
    assert_eq!(of(&roster, "4 과제.hwp"), ask(&["4 이바다"], "number only"));
}

#[test]
fn a_number_alone_only_asks() {
    let roster = roster();
    for name in [
        "15.hwp",
        "15번.hwp",
        "(15).hwp",
        "15 과제.hwp",
        "15. 과제.hwp",
        "15번 독서록.hwp",
        "15번독서록.hwp",
        "독서록 15번.hwp",
        "3-2-15.hwp",
        "3-2-15 과제.hwp",
        "3215.hwp",
        "15 (1).hwp",
        "15 - 복사본.hwp",
        "15 최종.hwp",
        "20270302_15.hwp",
    ] {
        let expected = ask(&["15 김하늘"], "number only");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    assert_eq!(of(&roster, "1. 과제.hwp"), ask(&["1 한별"], "number only"));
    for name in [
        "45.hwp",
        "0.hwp",
        "과제 15.hwp",
        "과제15.hwp",
        "독서록_15.hwp",
        "15쪽.hwp",
        "15번 문제.hwp",
        "1단원 평가지.hwp",
        "1학기 계획.hwp",
        "3-2.hwp",
        "3-2 수학.hwp",
        "3학년 2반.hwp",
        "IMG_15.jpg",
        "DSC00015.jpg",
        "KakaoTalk_20270302_101112345_15.jpg",
        "v15.hwp",
        "1215.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
}

#[test]
fn a_school_number_is_as_good_as_a_name() {
    let roster = roster();
    let expected = Got::Sure(vec!["15 김하늘".to_owned()], "school number");
    for name in [
        "30215.hwp",
        "30215_과제.hwp",
        "과제_30215.hwp",
        "30215 (1).hwp",
        "30215 이순신 독후감.hwp",
        "3학년 2반 15번.hwp",
        "3학년2반15번 독서록.hwp",
        "30215 하늘이꺼.hwp",
        "30215 김하눌.hwp",
    ] {
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    // Beside the name of somebody else it is not.
    assert_eq!(
        of(&roster, "30215 민수꺼.hwp"),
        ask(&["15 김하늘", "5 김민수"], "number only")
    );
    // Not even when the list does not know that name.
    for name in [
        "30215 강도윤 독서록.hwp",
        "30215 강도윤의 독서록.hwp",
        "30215_강도윤이 씀.hwp",
        "30215강도윤독서록.hwp",
        "3학년 2반 15번 강도윤꺼.hwp",
    ] {
        let expected = ask(&["15 김하늘"], "number only");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    // What only begins like a name is none.
    for name in [
        "30215 조사결과.hwp",
        "30215 연구보고서.hwp",
        "30215 이순신독후감.hwp",
        "30215 고양이가 좋아.hwp",
        "30215 주장하는 글.hwp",
    ] {
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    // Where the class has no grade and room it is a number like any other.
    let plain = roster_of(&[(0, 0, &[(15, "김하늘")])]);
    assert_eq!(of(&plain, "30215.hwp"), ask(&["15 김하늘"], "number only"));
}

#[test]
fn a_number_behind_a_class_may_count_something_else() {
    let roster = roster();
    // A day, the parts of something, and a phone.
    for name in [
        "3학년 2반 3.15 현장학습.jpg",
        "3학년 2반 12.24 파티.jpg",
        "3학년 2반 12/24 파티.jpg",
        "3학년 2반 27.3.2.hwp",
        "3학년 2반 3-1 수학.hwp",
        "3학년 2반 3_15 현장학습.jpg",
        "3학년 2반 1-3모둠.pptx",
        "3학년 2반 010-0000-1234.hwp",
        "2반 3.15 현장학습.jpg",
        "3-2반 3.15 현장학습.jpg",
        "3-2 3.15 현장학습.jpg",
        "3-2 12.24 파티.jpg",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
    // One alone is rather the pupil's than the number of a picture, but nothing says so.
    for (name, who) in [
        ("3학년 2반_1.jpg", "1 한별"),
        ("3학년 2반_27.jpg", "27 장다래"),
        ("3학년 2반 1. 자리표.hwp", "1 한별"),
        ("3학년 2반 15.hwp", "15 김하늘"),
        ("3-2반 15 독서록.hwp", "15 김하늘"),
        ("2반 15.hwp", "15 김하늘"),
    ] {
        assert_eq!(of(&roster, name), ask(&[who], "number only"), "{name}");
    }
    assert_eq!(matcher(&roster).folder("3학년 2반_1"), None);
    assert_eq!(
        within(&roster, "3학년 2반_1", "숙제.hwp"),
        Got::Nobody,
        "a folder that is surely of nobody"
    );
    // With a name it agrees or it does not.
    assert_eq!(of(&roster, "3학년 2반 15 김하늘.hwp"), sure(&["15 김하늘"]));
    assert_eq!(
        of(&roster, "3학년 2반 3.15 김하늘.hwp"),
        sure(&["15 김하늘"])
    );
    assert_eq!(
        of(&roster, "3학년 2반 2 김하늘.hwp"),
        ask(&["15 김하늘", "2 이바다"], "other number")
    );
    assert_eq!(
        of(&roster, "김하늘 독서록 3학년 5반 15.hwp"),
        ask(&["15 김하늘"], "other class")
    );
    let roster = small(&[(3, "김하늘"), (5, "이바다"), (15, "김하늘")]);
    for name in ["3학년 2반 3.15 김하늘.hwp", "3-2 3.15 김하늘.hwp"] {
        let both = ask(&["3 김하늘", "15 김하늘"], "same name");
        assert_eq!(of(&roster, name), both, "{name}");
    }
    for name in ["3학년 2반 3 김하늘.hwp", "3-2 3 김하늘.hwp"] {
        assert_eq!(of(&roster, name), sure(&["3 김하늘"]), "{name}");
    }
}

#[test]
fn a_school_number_of_another_class_is_nobodys() {
    let roster = roster();
    for name in [
        "30515.hwp",
        "30515_과제.hwp",
        "30299.hwp",
        "3-5-15.hwp",
        "3학년 5반 15번.hwp",
        "5반 15번 독서록.hwp",
        "3515.hwp",
        "30515 하늘이꺼.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
    // A pupil of the same name there is not ours, and a wrong number is no proof of it.
    for name in [
        "30515 김하늘.hwp",
        "3-5-15 김하늘.hwp",
        "3학년 5반 15번 김하늘.hwp",
        "3학년 5반 김하늘.hwp",
        "5반 김하늘.hwp",
        "김하늘 30515.hwp",
        "3학년 5반 독서록 김하늘.hwp",
    ] {
        let expected = ask(&["15 김하늘"], "other class");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
}

#[test]
fn the_longer_name_takes_the_letters() {
    let roster = small(&[(1, "김하"), (2, "김하늘"), (3, "하늘"), (4, "남궁하늘")]);
    assert_eq!(of(&roster, "김하늘 독서록.hwp"), sure(&["2 김하늘"]));
    assert_eq!(of(&roster, "김하늘독서록.hwp"), sure(&["2 김하늘"]));
    assert_eq!(of(&roster, "김하 독서록.hwp"), sure(&["1 김하"]));
    assert_eq!(of(&roster, "김하.hwp"), sure(&["1 김하"]));
    assert_eq!(of(&roster, "1 김하.hwp"), sure(&["1 김하"]));
    assert_eq!(of(&roster, "남궁하늘.hwp"), sure(&["4 남궁하늘"]));
}

#[test]
fn a_name_that_a_service_has_cut_asks() {
    let roster = small(&[(1, "김하"), (2, "김하늘"), (3, "이바다"), (4, "남궁하늘")]);
    // At the end of a longer text it may be what is left of the other one.
    for name in ["독서감상문_김하.hwp", "[국어] 독서감상문 쓰기 김하.hwp"] {
        let both = ask(&["1 김하", "2 김하늘"], "in a word");
        assert_eq!(of(&roster, name), both, "{name}");
    }
    assert_eq!(of(&roster, "독서감상문_01 김하.hwp"), sure(&["1 김하"]));
    assert_eq!(of(&roster, "독서감상문_김하 최종.hwp"), sure(&["1 김하"]));
    // The sign of a cut says so wherever it stands.
    for name in ["김하….hwp", "김하...hwp", "김하~1.HWP", "김하\u{fffd}.hwp"] {
        let both = ask(&["1 김하", "2 김하늘"], "in a word");
        assert_eq!(of(&roster, name), both, "{name}");
    }
    assert_eq!(
        of(&roster, "독서록_남궁하….hwp"),
        ask(&["4 남궁하늘"], "one letter")
    );
    assert_eq!(
        of(&roster, "독서록_이바….hwp"),
        ask(&["3 이바다"], "one letter")
    );
    assert_eq!(of(&roster, "독서록_이….hwp"), Got::Nobody);
    // What is cut behind a whole name does no harm.
    assert_eq!(of(&roster, "이바다 독서감….hwp"), sure(&["3 이바다"]));
}

#[test]
fn a_short_name_by_itself_is_sure() {
    let roster = roster();
    for name in [
        "한별.hwp",
        "1 한별.hwp",
        "한별 독서록.hwp",
        "독서록_한별.hwp",
        "독서록(한별).hwp",
        "한별1.hwp",
        "1한별.hwp",
        "3학년 2반 1번 한별.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["1 한별"]), "{name}");
    }
}

#[test]
fn a_short_name_inside_a_word_asks() {
    let roster = roster();
    for (name, who) in [
        ("이수독서록.hwp", "7 이수"),
        ("한별이 독서록.hwp", "1 한별"),
        ("한별꺼.hwp", "1 한별"),
        ("독서록한별.hwp", "1 한별"),
        ("밤하늘의 한별빛.hwp", "1 한별"),
    ] {
        assert_eq!(of(&roster, name), ask(&[who], "in a word"), "{name}");
    }
    // Whoever it is, it may be one letter off somebody else too.
    assert_eq!(
        of(&roster, "김이수 독서록.hwp"),
        ask(&["7 이수", "5 김민수"], "in a word")
    );
}

#[test]
fn a_short_name_with_its_number_is_sure() {
    let roster = roster();
    for (name, who) in [
        ("7이수독서록.hwp", "7 이수"),
        ("7번이수독서록.hwp", "7 이수"),
        ("07_이수독서록.hwp", "7 이수"),
        ("30207이수독서록.hwp", "7 이수"),
        ("13 정의.hwp", "13 정의"),
        ("이수 7번.hwp", "7 이수"),
        ("30207 독서록 이수.hwp", "7 이수"),
        ("독서록 07 이수.hwp", "7 이수"),
        ("1 한별이 독서록.hwp", "1 한별"),
    ] {
        assert_eq!(of(&roster, name), sure(&[who]), "{name}");
    }
    assert_eq!(
        of(&roster, "3 이수독서록.hwp"),
        ask(&["7 이수", "3 최솔"], "other number")
    );
}

#[test]
fn a_common_word_is_no_name() {
    let roster = roster();
    for name in [
        "이수증.hwp",
        "저녁노을.hwp",
        "우리집.hwp",
        "어린이사랑.hwp",
        "어린이사랑반 안내문.hwp",
        "정의롭게 살기.hwp",
        "김정호수공원.hwp",
    ] {
        let got = of(&roster, name);
        assert!(!matches!(got, Got::Sure(..)), "{name}: {got:?}");
    }
    assert_eq!(of(&roster, "이수증.hwp"), Got::Nobody);
    assert_eq!(of(&roster, "저녁노을.hwp"), Got::Nobody);
    assert_eq!(of(&roster, "어린이사랑반 안내문.hwp"), Got::Nobody);
    // The number in front of it is still one.
    assert_eq!(of(&roster, "7이수증.hwp"), ask(&["7 이수"], "number only"));
}

#[test]
fn a_name_that_is_a_word_too_needs_a_second_sign() {
    let roster = roster();
    for (name, who) in [
        // `과정 이수` is a course, `정의 사회` a just society, and the other made maps.
        ("과정 이수.hwp", "7 이수"),
        ("이수 시간표.hwp", "7 이수"),
        ("정의 사회 구현.hwp", "13 정의"),
        ("김정호 독후감.hwp", "26 김정호"),
        ("정다운 친구들.hwp", "22 정다운"),
    ] {
        assert_eq!(of(&roster, name), ask(&[who], "in a word"), "{name}");
    }
    for (name, who) in [
        ("26 김정호 독후감.hwp", "26 김정호"),
        ("3학년 2반 정다운.hwp", "22 정다운"),
    ] {
        assert_eq!(of(&roster, name), sure(&[who]), "{name}");
    }
}

#[test]
fn a_name_that_every_list_of_words_has_needs_one_too() {
    let roster = small(&[(4, "이슬비"), (5, "채송화"), (6, "진달래")]);
    for (name, who) in [
        ("채송화 키우기 보고서.hwp", "5 채송화"),
        ("이슬비 내리는 날.hwp", "4 이슬비"),
        ("진달래꽃.hwp", "6 진달래"),
    ] {
        assert_eq!(of(&roster, name), ask(&[who], "in a word"), "{name}");
    }
    for name in [
        "5 채송화 키우기.hwp",
        "5번 채송화.hwp",
        "30205 채송화.hwp",
        "3학년 2반 채송화.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["5 채송화"]), "{name}");
    }
}

#[test]
fn words_that_run_into_each_other_make_no_name() {
    let roster = roster();
    for name in [
        // 물놀이 and 바다, 친구들이 and 사랑해.
        "물놀이바다여행.hwp",
        "친구들이사랑해요.hwp",
        "이 바다에서.hwp",
        "이 바다.hwp",
        "많이 사랑해요.hwp",
    ] {
        assert!(
            !matches!(of(&roster, name), Got::Sure(..)),
            "{name}: {:?}",
            of(&roster, name)
        );
    }
    // A name that is spread out says so by its number.
    assert_eq!(of(&roster, "15 김 하늘.hwp"), sure(&["15 김하늘"]));
    assert_eq!(of(&roster, "3번 최 솔.hwp"), sure(&["3 최솔"]));
    assert_eq!(of(&roster, "김 하늘.hwp"), ask(&["15 김하늘"], "in a word"));
    assert_eq!(of(&roster, "최 솔직한 글.hwp"), Got::Nobody);
}

#[test]
fn names_side_by_side_are_a_group() {
    let roster = roster();
    for (name, who) in [
        ("김하늘, 이바다 발표.pptx", &["15 김하늘", "2 이바다"][..]),
        ("김하늘 이바다.pptx", &["15 김하늘", "2 이바다"]),
        ("김하늘&이바다.pptx", &["15 김하늘", "2 이바다"]),
        ("김하늘·이바다 발표.pptx", &["15 김하늘", "2 이바다"]),
        ("발표(김하늘, 이바다).pptx", &["15 김하늘", "2 이바다"]),
        ("김하늘+최솔+한별.pptx", &["15 김하늘", "3 최솔", "1 한별"]),
        (
            "김하늘이바다최솔.pptx",
            &["15 김하늘", "2 이바다", "3 최솔"],
        ),
        (
            "1모둠 김하늘 이바다 최솔.pptx",
            &["15 김하늘", "2 이바다", "3 최솔"],
        ),
        (
            "1모둠_김하늘_이바다_최솔.pptx",
            &["15 김하늘", "2 이바다", "3 최솔"],
        ),
        ("2조 김하늘-이바다.pptx", &["15 김하늘", "2 이바다"]),
        ("3 최솔 5 김민수.pptx", &["3 최솔", "5 김민수"]),
        ("3번 최솔, 5번 김민수.pptx", &["3 최솔", "5 김민수"]),
        ("3_최솔_5_김민수.pptx", &["3 최솔", "5 김민수"]),
        ("최솔(3), 김민수(5).pptx", &["3 최솔", "5 김민수"]),
        ("3 최솔, 김민수 발표.pptx", &["3 최솔", "5 김민수"]),
    ] {
        assert_eq!(of(&roster, name), sure(who), "{name}");
    }
}

#[test]
fn two_names_apart_ask() {
    let roster = roster();
    for name in [
        "김하늘_내 친구 이바다.hwp",
        "김하늘 - 이바다.hwp",
        "김하늘_이바다.hwp",
        "김하늘 독서록 이바다.hwp",
        "김하늘과 이바다.hwp",
        // To somebody, or about somebody.
        "김하늘 이바다에게 쓰는 편지.hwp",
        "동료평가 김하늘 이바다.hwp",
        "생일 축하 편지 김하늘, 이바다.hwp",
        "1모둠 동료평가 김하늘 이바다.hwp",
        "1모둠 김하늘이 이바다를 칭찬.hwp",
        // 김하늘이 and 바다, or the two of them.
        "김하늘이바다발표.hwp",
    ] {
        let expected = ask(&["15 김하늘", "2 이바다"], "two names");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    assert_eq!(
        of(&roster, "김하늘 한별이 발표.hwp"),
        ask(&["15 김하늘", "1 한별"], "two names")
    );
    // What only looks like a second name changes nothing.
    for name in [
        "김하늘 이수증.hwp",
        "김하늘 과목이수.hwp",
        "김하늘 정의로운 사회.hwp",
        "김하늘 김하늘 독서록.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
}

#[test]
fn a_second_name_that_runs_on_is_not_forgotten() {
    let roster = roster();
    for (name, who) in [
        ("김하늘, 한별발표.pptx", &["15 김하늘", "1 한별"][..]),
        (
            "1모둠 김하늘, 이바다, 한별발표.pptx",
            &["15 김하늘", "2 이바다", "1 한별"],
        ),
        (
            "김하늘,이바다,최솔독서신문.pptx",
            &["15 김하늘", "2 이바다", "3 최솔"],
        ),
        ("김하늘한별발표.pptx", &["15 김하늘", "1 한별"]),
        ("김하늘 한별독서록.hwp", &["15 김하늘", "1 한별"]),
        ("김하늘_한별독서록.hwp", &["15 김하늘", "1 한별"]),
        ("김하늘과이바다.pptx", &["15 김하늘", "2 이바다"]),
        ("김하늘이랑이바다.hwp", &["15 김하늘", "2 이바다"]),
        ("김하늘하고 한별발표.hwp", &["15 김하늘", "1 한별"]),
        ("김하늘 및 한별발표.hwp", &["15 김하늘", "1 한별"]),
        ("독서록한별, 김하늘.hwp", &["1 한별", "15 김하늘"]),
        ("김하늘, 이수발표.pptx", &["15 김하늘", "7 이수"]),
        ("김하늘이수발표.pptx", &["15 김하늘", "7 이수"]),
        ("김하늘 발표 한별발표.pptx", &["15 김하늘", "1 한별"]),
        (
            "1모둠 발표 김하늘 자료 한별과제물.pptx",
            &["15 김하늘", "1 한별"],
        ),
    ] {
        assert_eq!(of(&roster, name), ask(who, "two names"), "{name}");
    }
    // A word that holds the letters of a name by chance is no second one.
    for name in [
        "김하늘 물놀이바다여행.hwp",
        "1모둠 김하늘 과목이수.hwp",
        "1모둠 김하늘 정의로운 사회.hwp",
        "김하늘, 이수증.hwp",
        "한별초등학교 김하늘.hwp",
        "김하늘, 한별중학교 신문.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
}

#[test]
fn a_number_beside_one_of_a_row_leaves_the_others_open() {
    let roster = roster();
    for (name, who) in [
        (
            "15 김하늘, 정다운 발표.pptx",
            &["15 김하늘", "22 정다운"][..],
        ),
        ("15 김하늘, 이수 발표.pptx", &["15 김하늘", "7 이수"]),
        ("2번 이바다, 정다운 발표.pptx", &["2 이바다", "22 정다운"]),
        ("1모둠 15 김하늘, 정다운.pptx", &["15 김하늘", "22 정다운"]),
        ("15 김하늘과 이바다 발표.pptx", &["15 김하늘", "2 이바다"]),
        ("15 김하늘이랑 이바다.pptx", &["15 김하늘", "2 이바다"]),
        ("15 김하늘 및 이바다 발표.pptx", &["15 김하늘", "2 이바다"]),
        ("이바다와 15 김하늘.pptx", &["2 이바다", "15 김하늘"]),
        // Other words are between them, but the file says that it is of a group.
        (
            "1모둠 15 김하늘 발표 이바다.pptx",
            &["15 김하늘", "2 이바다"],
        ),
        (
            "3 최솔, 정다운 친구소개 김민수.hwp",
            &["3 최솔", "22 정다운", "5 김민수"],
        ),
    ] {
        assert_eq!(of(&roster, name), ask(who, "two names"), "{name}");
    }
    // Each with its own number leaves nothing open.
    assert_eq!(
        of(&roster, "15 김하늘, 22 정다운 발표.pptx"),
        sure(&["15 김하늘", "22 정다운"])
    );
    // And the number that is against a name of a row is somebody's.
    assert_eq!(
        of(&roster, "2 김하늘, 최솔 발표.pptx"),
        ask(&["15 김하늘", "3 최솔", "2 이바다"], "two names")
    );
}

#[test]
fn those_of_a_row_who_are_called_by_less_are_asked_about() {
    let roster = roster();
    for (name, who) in [
        (
            "1모둠 김하늘 민수 바다.pptx",
            &["15 김하늘", "5 김민수", "2 이바다"][..],
        ),
        (
            "김하늘, 이바다, 민수 발표.pptx",
            &["15 김하늘", "2 이바다", "5 김민수"],
        ),
        ("김하늘 이바디 발표.pptx", &["15 김하늘", "2 이바다"]),
        ("김하늘이랑 민수.pptx", &["15 김하늘", "5 김민수"]),
        ("김하늘, 바다 발표.pptx", &["15 김하늘", "2 이바다"]),
        ("민수, 김하늘 발표.pptx", &["15 김하늘", "5 김민수"]),
        ("15 김하늘 민수 발표.pptx", &["15 김하늘", "5 김민수"]),
        (
            "김하늘 민수 바다 발표.pptx",
            &["15 김하늘", "5 김민수", "2 이바다"],
        ),
    ] {
        assert_eq!(of(&roster, name), ask(who, "two names"), "{name}");
    }
    // A title is none of them, and who is there already is no second one.
    for name in [
        "김하늘 바다 그림.hwp",
        "김하늘 하늘 사진.hwp",
        "1모둠 김하늘 하늘이꺼.hwp",
        "김하늘 보라색 그림.hwp",
        "김하늘 조사결과.hwp",
        "김하늘, 다운로드.hwp",
        "김하늘 우리 민수네.hwp",
        "15 김하늘 친구소개 민수.hwp",
        "15 김하늘 민수 생일 축하 편지.hwp",
        "김하늘 민수에게 쓰는 편지.hwp",
        "김하늘 민수의 모험.hwp",
        "김하늘_서준이네 가게.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["15 김하늘"]), "{name}");
    }
}

#[test]
fn the_name_with_its_number_owns_the_file() {
    let roster = roster();
    for name in [
        "3 최솔 친구소개 김민수.hwp",
        "3 최솔 친구 김민수에게.hwp",
        "3번 최솔_김민수를 칭찬합니다.hwp",
        "03 최솔 김민수 생일 축하 편지.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["3 최솔"]), "{name}");
    }
    assert_eq!(
        of(&roster, "3 최솔 친구소개 5 김민수.hwp"),
        ask(&["3 최솔", "5 김민수"], "two names")
    );
}

#[test]
fn a_file_to_a_pupil_or_about_one_is_not_surely_theirs() {
    let roster = roster();
    for name in [
        "이바다에게.hwp",
        "이바다에게 쓰는 편지.hwp",
        "이바다한테.hwp",
        "내 친구 이바다.hwp",
        "내친구 이바다.hwp",
        "짝꿍 이바다 소개.hwp",
        "To. 이바다.hwp",
        "이바다를 칭찬합니다.hwp",
    ] {
        assert_eq!(of(&roster, name), ask(&["2 이바다"], "about"), "{name}");
    }
    for name in [
        "2 이바다에게.hwp",
        "내 친구_이바다.hwp",
        "이바다 친구소개.hwp",
        "이바다 편지.hwp",
        "이바다의 친구들.hwp",
    ] {
        assert_eq!(of(&roster, name), sure(&["2 이바다"]), "{name}");
    }
}

#[test]
fn a_list_of_those_who_are_missing_hands_nothing_in() {
    let roster = roster();
    for name in [
        "미제출 이바다.hwp",
        "이바다 미제출.hwp",
        "미제출_2 이바다.hwp",
        "미제출명단(이바다).hwp",
    ] {
        assert_eq!(of(&roster, name), ask(&["2 이바다"], "about"), "{name}");
    }
    for name in [
        "미제출 명단(이바다, 최솔).hwp",
        "이바다, 최솔 제외.hwp",
        "명단 2 이바다 3 최솔.hwp",
    ] {
        let expected = ask(&["2 이바다", "3 최솔"], "about");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    assert_eq!(
        of(&roster, "미제출 30215.hwp"),
        ask(&["15 김하늘"], "number only")
    );
}

#[test]
fn a_given_name_asks_all_it_fits() {
    let roster = roster();
    for name in ["하늘이꺼.pptx", "하늘.hwp", "독서록_하늘이.hwp"] {
        let expected = ask(&["4 남궁하늘", "15 김하늘"], "given name only");
        assert_eq!(of(&roster, name), expected, "{name}");
    }
    assert_eq!(
        of(&roster, "하늘 김 - 과제.docx"),
        ask(&["4 남궁하늘", "15 김하늘"], "given name only")
    );
    // Its number tells who is the likeliest, and no more.
    assert_eq!(
        of(&roster, "15 하늘이꺼.pptx"),
        ask(&["15 김하늘", "4 남궁하늘"], "given name only")
    );
    // Whoever the number is of may have drawn the sea.
    assert_eq!(
        of(&roster, "3 바다 그림.pptx"),
        ask(&["2 이바다", "3 최솔"], "given name only")
    );
    for name in ["밤하늘.hwp", "하늘색 그림.hwp", "하늘나라.hwp"] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
}

#[test]
fn another_family_name_is_one_letter_off() {
    let roster = roster();
    assert_eq!(
        of(&roster, "이민수 독서록.hwp"),
        ask(&["5 김민수"], "one letter")
    );
}

#[test]
fn one_letter_off_asks() {
    let roster = roster();
    for name in [
        "김하눌.hwp",
        "15 김하눌.hwp",
        "15번김하눌.hwp",
        "김하눌독서록.hwp",
        "독서록_김하눌.hwp",
        "15김하느.hwp",
    ] {
        assert_eq!(
            of(&roster, name),
            ask(&["15 김하늘"], "one letter"),
            "{name}"
        );
    }
    assert_eq!(
        of(&roster, "남궁하눌.hwp"),
        ask(&["4 남궁하늘"], "one letter")
    );
    // In the middle of a word, in a short name, and in a word that everybody knows it is chance.
    for name in ["독서록김하눌.hwp", "한솔.hwp", "김하고.hwp"] {
        let is_sure = matches!(of(&roster, name), Got::Sure(..));
        assert!(!is_sure, "{name}");
    }
    // The short name that stands there is no reason to forget the other.
    let roster = small(&[(6, "김하"), (15, "김하늘")]);
    assert_eq!(
        of(&roster, "김하눌.hwp"),
        ask(&["6 김하", "15 김하늘"], "in a word")
    );
    let roster = small(&[(1, "이상현"), (2, "최고은"), (3, "이순진")]);
    for name in [
        "이상한 나라 독후감.hwp",
        "최고의 책.hwp",
        "이순신 독후감.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
}

#[test]
fn another_name_added_by_hand_is_sure() {
    let mut roster = small(&[(1, "응우옌 티 하늘"), (2, "김하늘"), (3, "이바다")]);
    let pupils = &mut roster.classes[0].pupils;
    pupils[0].also.push("Haneul Nguyen".to_owned());
    pupils[1].also.push("하늘이".to_owned());
    pupils[2].also.push("바다".to_owned());
    for (name, who) in [
        ("응우옌 티 하늘.hwp", "1 응우옌 티 하늘"),
        ("응우옌티하늘.hwp", "1 응우옌 티 하늘"),
        ("응우옌_티_하늘 과제.hwp", "1 응우옌 티 하늘"),
        ("Haneul Nguyen.docx", "1 응우옌 티 하늘"),
        ("homework_HANEUL_NGUYEN.docx", "1 응우옌 티 하늘"),
        ("haneulnguyen.docx", "1 응우옌 티 하늘"),
        ("하늘이꺼.hwp", "2 김하늘"),
        ("하늘이 독서록.hwp", "2 김하늘"),
        ("바다.hwp", "3 이바다"),
        ("3 바다꺼.hwp", "3 이바다"),
    ] {
        assert_eq!(of(&roster, name), sure(&[who]), "{name}");
    }
    assert_eq!(
        of(&roster, "바다생물 조사.hwp"),
        Got::Nobody,
        "a common word"
    );
    assert_eq!(
        of(&roster, "haneulnguyens.docx"),
        Got::Nobody,
        "the name of somebody else"
    );
}

#[test]
fn a_name_from_abroad_is_known_with_and_without_its_accents() {
    let roster = small(&[
        (1, "Nguyễn Văn An"),
        (2, "O'Neill Jane-Mary"),
        (3, "김하늘"),
    ]);
    for (name, who) in [
        ("Nguyễn Văn An.docx", "1 Nguyễn Văn An"),
        ("nguyen van an homework.docx", "1 Nguyễn Văn An"),
        ("NGUYEN-VAN-AN.docx", "1 Nguyễn Văn An"),
        ("ONeill Jane Mary.docx", "2 O'Neill Jane-Mary"),
    ] {
        assert_eq!(of(&roster, name), sure(&[who]), "{name}");
    }
    assert_eq!(
        of(&roster, "nguyen.docx"),
        ask(&["1 Nguyễn Văn An"], "given name only")
    );
}

#[test]
fn a_folder_of_a_pupil_makes_its_files_sure() {
    let roster = roster();
    let expected = Got::Sure(vec!["15 김하늘".to_owned()], "folder");
    for folder in ["15 김하늘", "김하늘", "30215", "김하늘 과제물"] {
        for name in [
            "숙제.hwp",
            "제목 없음.hwp",
            "1. 과제.hwp",
            "2 과제.hwp",
            "하늘이꺼.hwp",
            "김하눌.hwp",
            "바다 그림.hwp",
            "이바다에게.hwp",
            "이수독서록.hwp",
            "20270302_101112.jpg",
        ] {
            assert_eq!(within(&roster, folder, name), expected, "{folder} / {name}");
        }
        assert_eq!(
            within(&roster, folder, "김하늘 숙제.hwp"),
            sure(&["15 김하늘"])
        );
        assert_eq!(
            within(&roster, folder, "김하늘, 이바다 발표.hwp"),
            sure(&["15 김하늘", "2 이바다"])
        );
    }
    // The folder of a day or a task says nothing.
    for folder in ["3월 과제", "독서록", "1. 독서록", "1모둠", "3-2", ""] {
        assert_eq!(within(&roster, folder, "숙제.hwp"), Got::Nobody, "{folder}");
        assert_eq!(within(&roster, folder, "김하늘.hwp"), sure(&["15 김하늘"]));
    }
    // Nor is the name of a folder cut at its dot.
    assert_eq!(within(&roster, "15.김하늘", "숙제.hwp"), expected);
}

#[test]
fn a_folder_and_a_name_that_differ_ask() {
    let roster = roster();
    for name in ["이바다.hwp", "2 이바다 숙제.hwp", "30202.hwp", "이바디.hwp"] {
        let expected = ask(&["2 이바다", "15 김하늘"], "folder differs");
        assert_eq!(within(&roster, "김하늘", name), expected, "{name}");
    }
    assert_eq!(
        within(&roster, "김하늘", "이바다, 최솔 발표.hwp"),
        ask(&["2 이바다", "3 최솔", "15 김하늘"], "folder differs")
    );
    assert_eq!(
        within(&roster, "김하늘", "30515 과제.hwp"),
        ask(&["15 김하늘"], "folder differs")
    );
    assert_eq!(
        within(&roster, "김하늘", "김하늘_이바다.hwp"),
        ask(&["15 김하늘", "2 이바다"], "two names")
    );
    // A folder that two pupils could have tells as much as the name does.
    let roster = small(&[(3, "김하늘"), (15, "김하늘")]);
    assert_eq!(
        within(&roster, "김하늘", "숙제.hwp"),
        ask(&["3 김하늘", "15 김하늘"], "same name")
    );
    assert_eq!(
        within(&roster, "15 김하늘", "김하늘.hwp"),
        Got::Sure(vec!["15 김하늘".to_owned()], "folder")
    );
}

#[test]
fn a_name_that_is_a_word_too_differs_from_the_folder_when_it_stands_alone() {
    let roster = roster();
    for name in ["정다운 독서록.hwp", "정다운.hwp", "독서록 정다운.hwp"] {
        let expected = ask(&["22 정다운", "15 김하늘"], "folder differs");
        assert_eq!(within(&roster, "15 김하늘", name), expected, "{name}");
    }
    let folder = |who: &str| Got::Sure(vec![who.to_owned()], "folder");
    // A part of another word says less than the folder does.
    for name in ["이수독서록.hwp", "정의로운 사회.hwp"] {
        let got = within(&roster, "15 김하늘", name);
        assert_eq!(got, folder("15 김하늘"), "{name}");
    }
    assert_eq!(within(&roster, "이수", "이수.hwp"), folder("7 이수"));
    assert_eq!(
        within(&roster, "이수", "이수, 정다운 발표.hwp"),
        ask(&["7 이수", "22 정다운"], "two names")
    );
}

#[test]
fn a_folder_of_a_group_is_that_of_all_of_it() {
    let roster = roster();
    let folder = |who: &[&str]| {
        let who = who.iter().map(|who| (*who).to_owned());
        Got::Sure(who.collect(), "folder")
    };
    let three = ["15 김하늘", "2 이바다", "3 최솔"];
    let group = "1모둠 김하늘 이바다 최솔";
    assert_eq!(within(&roster, group, "발표.pptx"), folder(&three));
    assert_eq!(
        within(&roster, "김하늘, 이바다", "발표.pptx"),
        folder(&three[..2])
    );
    // One of them alone may have a file there too.
    assert_eq!(within(&roster, group, "이바다.hwp"), sure(&["2 이바다"]));
    assert_eq!(
        within(&roster, group, "김하늘, 최솔 발표.hwp"),
        sure(&["15 김하늘", "3 최솔"])
    );
    // What points to one of them, or to somebody else, leaves the others open.
    assert_eq!(
        within(&roster, group, "2. 발표.pptx"),
        ask(&["2 이바다", "15 김하늘", "3 최솔"], "number only")
    );
    assert_eq!(
        within(&roster, group, "민수꺼.pptx"),
        ask(
            &["5 김민수", "15 김하늘", "2 이바다", "3 최솔"],
            "given name only"
        )
    );
    assert_eq!(
        within(&roster, group, "김민수.pptx"),
        ask(
            &["5 김민수", "15 김하늘", "2 이바다", "3 최솔"],
            "folder differs"
        )
    );
    assert_eq!(
        within(&roster, group, "30515 발표.pptx"),
        ask(&three, "folder differs")
    );
    // A folder that has to be asked about tells as much as a file does.
    assert_eq!(
        within(&roster, "김하늘과 이바다", "발표.pptx"),
        ask(&["15 김하늘", "2 이바다"], "two names")
    );
}

#[test]
fn a_folder_that_is_called_like_a_pupil_and_nothing_else_is_that_pupils() {
    let roster = roster();
    let matcher = matcher(&roster);
    let whose = |folder: &str| {
        let who = matcher.folder(folder);
        who.map(|who| named(&roster, &[who]).concat())
    };
    for (folder, who) in [
        ("정다운", "22 정다운"),
        ("22 정다운", "22 정다운"),
        ("정다운 22", "22 정다운"),
        ("정다운(22)", "22 정다운"),
        ("22번 정다운", "22 정다운"),
        ("정 다운", "22 정다운"),
        ("이수", "7 이수"),
        ("정의", "13 정의"),
        ("김정호", "26 김정호"),
        ("김 하늘", "15 김하늘"),
        ("3학년 2반 이수", "7 이수"),
    ] {
        assert_eq!(whose(folder).as_deref(), Some(who), "{folder}");
    }
    assert_eq!(
        within(&roster, "정다운", "숙제.hwp"),
        Got::Sure(vec!["22 정다운".to_owned()], "folder")
    );
    for folder in [
        "과정 이수",
        "정의 사회",
        "이수증",
        "2 정다운",
        "3학년 5반 정다운",
        "이수 정의",
    ] {
        assert_eq!(whose(folder), None, "{folder}");
    }
}

#[test]
fn a_folder_is_a_pupils_when_its_name_says_one() {
    let roster = roster();
    let matcher = matcher(&roster);
    let whose = |folder: &str| {
        let who = matcher.folder(folder);
        who.map(|who| named(&roster, &[who]).concat())
    };
    for folder in [
        "15 김하늘",
        "15_김하늘",
        "김하늘",
        "15.김하늘",
        "15번 김하늘",
        "30215 김하늘",
        "30215",
        "김하늘 과제",
    ] {
        assert_eq!(whose(folder).as_deref(), Some("15 김하늘"), "{folder}");
    }
    for folder in [
        "15",
        "1. 과제",
        "2 김하늘",
        "01_김하늘이",
        "김하늘 이바다",
        "이바다에게",
        "이수독서록",
        "과제",
        "3-2",
        "3학년 2반",
        "",
    ] {
        assert_eq!(whose(folder), None, "{folder}");
    }
}

#[test]
fn no_name_is_nobodys() {
    let roster = roster();
    for name in [
        "제목 없음.hwp",
        "제목 없는 문서.docx",
        "Untitled.docx",
        "문서1.docx",
        "새 문서.hwp",
        "프레젠테이션1.pptx",
        "과제.hwp",
        "IMG_1234.HEIC",
        "20270305_101112.jpg",
        "KakaoTalk_20270305_101112345.jpg",
        "KakaoTalk_Photo_2027-03-05-10-11-12.jpeg",
        "Screenshot_20270305-101112.png",
        "스크린샷 2027-03-05 101112.png",
        "image.png",
        "스캔0001.pdf",
        "강도윤 독서록.hwp",
        "1모둠.hwp",
        "",
        ".",
        ".hwp",
        " ",
        "___",
        "±èÇÏ´Ã.hwp",
        "\u{fffd}\u{fffd}.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
    assert_eq!(of(&Roster::default(), "15 김하늘.hwp"), Got::Nobody);
}

#[test]
fn one_who_left_is_known_and_never_proposed() {
    let mut roster = small(&[(1, "이민수"), (2, "김민수"), (3, "최솔")]);
    roster.classes[0].pupils[0].left = true;
    assert_eq!(of(&roster, "이민수 독서록.hwp"), sure(&["1 이민수"]));
    assert_eq!(
        of(&roster, "민수꺼.hwp"),
        ask(&["2 김민수"], "given name only")
    );
    assert_eq!(of(&roster, "1. 과제.hwp"), Got::Nobody);

    let mut roster = small(&[(1, "이수"), (2, "이바다"), (4, "김하늘")]);
    roster.classes[0].pupils[0].left = true;
    roster.classes[0].pupils[1].left = true;
    for name in [
        "이수독서록.hwp",
        "과정 이수.hwp",
        "이바다에게.hwp",
        "물놀이바다.hwp",
        "미제출 이바다.hwp",
        "2. 과제.hwp",
    ] {
        assert_eq!(of(&roster, name), Got::Nobody, "{name}");
    }
    assert_eq!(of(&roster, "이바다 독서록.hwp"), sure(&["2 이바다"]));
    assert_eq!(of(&roster, "1 이수독서록.hwp"), sure(&["1 이수"]));
    // Nor do they make a question of what is clear without them.
    for name in ["김하늘 이수 과정.hwp", "김하늘, 이수 발표.hwp"] {
        assert_eq!(of(&roster, name), sure(&["4 김하늘"]), "{name}");
    }
    assert_eq!(
        of(&roster, "4 이바다에게.hwp"),
        ask(&["4 김하늘"], "number only")
    );
}

#[test]
fn system_files_are_no_work() {
    for name in [
        "._김하늘.hwp",
        ".DS_Store",
        ".ds_store",
        "~$김하늘.docx",
        "Thumbs.db",
        "thumbs.db",
        "desktop.ini",
        ".~lock.김하늘.odt#",
        "Icon\r",
        "__MACOSX",
    ] {
        assert!(is_no_work(name), "{name}");
    }
    // What is left out is told to nobody, so nothing may be that could be a work.
    for name in [
        "김하늘.hwp",
        ".김하늘.hwp",
        "~김하늘.hwp",
        "$김하늘.docx",
        "김하늘.tmp",
        "desktop.ini.hwp",
        "my thumbs.db.zip",
        "icon",
        "",
    ] {
        assert!(!is_no_work(name), "{name}");
    }
}

fn lines(roster: &Roster, text: &str) -> Vec<(String, String)> {
    let found = matcher(roster).first_lines(text).into_iter();
    found
        .map(|(who, words)| (named(roster, &[who]).concat(), words))
        .collect()
}

fn told(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    let expected = expected.iter();
    expected
        .map(|(who, words)| ((*who).to_owned(), (*words).to_owned()))
        .collect()
}

#[test]
fn first_lines_name_the_pupil() {
    let roster = roster();
    for (text, who, words) in [
        ("독서록\n2 이바다\n오늘은", "2 이바다", "2 이바다"),
        ("독서록\n2번 이바다\n오늘은", "2 이바다", "2번 이바다"),
        ("3학년 2반 2번 이바다\n", "2 이바다", "3학년 2반 2번 이바다"),
        ("학년 반 번호\n이름: 이바다", "2 이바다", "이름: 이바다"),
        ("이름\t이바다\n", "2 이바다", "이름 이바다"),
        ("이 름 : 이 바 다\n", "2 이바다", "이 름 : 이 바 다"),
        ("독서감상문\n이바다\n책 제목", "2 이바다", "이바다"),
        ("독서감상문\n\n최  솔\n", "3 최솔", "최 솔"),
        ("독서감상문 (이바다)\n", "2 이바다", "이바다"),
        ("3학년 2반 이름(이바다)\n", "2 이바다", "이름(이바다)"),
        ("KIM의 글\n성명 김하늘\n", "15 김하늘", "성명 김하늘"),
    ] {
        assert_eq!(lines(&roster, text), told(&[(who, words)]), "{text}");
    }
    // Who wrote it comes before those it is about.
    let text = "내 친구들\n이름: 최솔\n나는 김하늘, 이바다, 김민수, 박서준과 놀았다.";
    assert_eq!(lines(&roster, text), told(&[("3 최솔", "이름: 최솔")]));
    // Four friends and no name of a writer: three of them, in the order of the text.
    let text = "나는 김하늘, 이바다, 김민수, 박서준과 놀았다.";
    let found = lines(&roster, text);
    let who: Vec<&str> = found.iter().map(|(who, _)| who.as_str()).collect();
    assert_eq!(who, ["15 김하늘", "2 이바다", "5 김민수"]);
    for text in [
        "",
        "\n\n",
        "이수증\n이 과정을 이수하였습니다",
        "이 바다에서 놀았다",
        "정의로운 나라",
        "2 강도윤",
    ] {
        assert_eq!(lines(&roster, text), [], "{text}");
    }
}

#[test]
fn nothing_tells_a_name_or_a_number() {
    let roster = roster();
    let matcher = matcher(&roster);
    let fit = matcher.file("2 김하늘.hwp", None);
    for shown in [format!("{matcher:#?}"), format!("{fit:#?}")] {
        assert!(
            !shown.contains("김하늘") && !shown.contains("OtherNumber(2"),
            "{shown}"
        );
    }
}

/// Words that stand around names, and things that look like names.
const AROUND: [&str; 48] = [
    " ",
    "_",
    "-",
    ". ",
    ", ",
    "(",
    ")",
    "[국어]",
    "독서록",
    "독후감",
    "숙제",
    "과제 2",
    "최종",
    "수정",
    " (1)",
    " - 복사본",
    "이",
    "의",
    "꺼",
    "에게",
    "친구",
    "1모둠",
    "2조",
    "3-2",
    "3학년 2반",
    "3월 2일",
    "20270302",
    "2027.3.2.",
    "3",
    "15",
    "15번",
    "30215",
    "30515",
    "3215",
    "0315",
    "1학기",
    "5반",
    "이수증",
    "과정 이수",
    "저녁노을",
    "하늘",
    "바다",
    "강도윤",
    "IMG_1234",
    "…",
    "물놀이",
    "정의로운",
    "편지",
];

/// What stands between two names of a row.
const BETWEEN: [&str; 14] = [
    " ", ", ", ",", "&", " & ", "·", "+", "/", "과 ", "과", "이랑 ", "하고 ", " 및 ", "",
];

/// Whether the words came together to a name that is not meant. `이수` and `정의` are in words of
/// [`AROUND`], and have no sign there that they are names.
fn holds_a_name(text: &str, but: &str) -> bool {
    let text = key(text);
    let mut others = NAMES.iter().filter(|name| **name != but);
    others.any(|name| !matches!(*name, "이수" | "정의") && text.contains(name))
}

/// The places of the names that no other word holds.
fn of_three_letters() -> Vec<usize> {
    let is_long = |at: &usize| NAMES[*at].chars().count() > 2;
    (0..NAMES.len()).filter(is_long).collect()
}

fn around() -> impl Strategy<Value = String> {
    let words = prop::collection::vec(prop::sample::select(&AROUND[..]), 0..5);
    words.prop_map(|words| words.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    /// Whatever stands around a whole name, its pupil is in the answer, and is not told to be missing.
    /// Nobody else is surely the owner whose name or number is not there.
    #[test]
    fn a_pupil_who_is_named_is_never_passed_over(
        before in around(),
        after in around(),
        nth in prop::sample::select(of_three_letters()),
    ) {
        let name = NAMES[nth];
        prop_assume!(!holds_a_name(&format!("{before} {name} {after}"), name));
        let roster = roster();
        let matcher = matcher(&roster);
        let pupil = &roster.classes[0].pupils[nth];
        let who = Who { class: roster.classes[0].id, pupil: pupil.id };
        // A space keeps the letters of two words from making a third name.
        let file = format!("{before} {name} {after}.hwp");
        match matcher.file(&file, None) {
            Fit::Sure { who: owners, .. } => {
                prop_assert_eq!(owners, vec![who], "{}", file);
            }
            Fit::Ask { who: asked, .. } => prop_assert!(asked.contains(&who), "{}", file),
            Fit::Nobody => prop_assert!(false, "{} is nobody's", file),
        }
    }

    /// Two names in a row are both in the answer, however they are joined and whatever runs on behind them.
    #[test]
    fn neither_of_two_in_a_row_is_passed_over(
        one in 0..NAMES.len(),
        other in 0..NAMES.len(),
        before in prop::sample::select(vec!["", "1모둠 ", "독서록 ", "2조_", "number"]),
        between in prop::sample::select(&BETWEEN[..]),
        after in prop::sample::select(vec!["", "발표", " 발표", "독서록", "보고서", "이", "이 발표", "_2", "숙제 최종"]),
    ) {
        prop_assume!(one != other);
        let (first, second) = (NAMES[one], NAMES[other]);
        let before = match before {
            "number" => format!("{} ", one + 1),
            before => before.to_owned(),
        };
        let file = format!("{before}{first}{between}{second}{after}.hwp");
        let roster = roster();
        let class = &roster.classes[0];
        let both = [one, other].map(|at| Who { class: class.id, pupil: class.pupils[at].id });
        let fit = matcher(&roster).file(&file, None);
        let (Fit::Sure { who, .. } | Fit::Ask { who, .. }) = &fit else {
            return Err(TestCaseError::fail(format!("{file} is nobody's")));
        };
        prop_assert!(both.iter().all(|one| who.contains(one)), "{}: {:?}", file, got(&roster, &fit));
    }

    /// Without a name of the class in it a file is nobody's for sure, but for a school number.
    #[test]
    fn no_name_gives_a_file_to_nobody(text in prop::collection::vec(prop::sample::select(&AROUND[..]), 0..7)) {
        let roster = roster();
        let file = format!("{}.hwp", text.concat());
        prop_assume!(!holds_a_name(&file, ""));
        if let Fit::Sure { who, why } = matcher(&roster).file(&file, None) {
            prop_assert_eq!(why, Why::SchoolNumber, "{}", file);
            prop_assert_eq!(who.len(), 1);
        }
    }

    #[test]
    fn no_text_makes_the_matching_fail(
        name in "\\PC{0,24}|[가-힣 0-9._()\\-김하늘이바다수…ᄀ-ᇿＡ-ｚ]{0,24}",
        folder in prop::option::of("\\PC{0,12}|[김하늘이바다수0-9 ]{0,8}"),
    ) {
        let roster = roster();
        let matcher = matcher(&roster);
        let fit = matcher.file(&name, folder.as_deref());
        if let Fit::Sure { who, .. } | Fit::Ask { who, .. } = fit {
            prop_assert!(!who.is_empty());
            let different: HashSet<Who> = who.iter().copied().collect();
            prop_assert_eq!(different.len(), who.len());
        }
        let _ = (matcher.folder(&name), is_no_work(&name));
        prop_assert!(matcher.first_lines(&name).len() <= 3);
    }
}

/// A name of nobody for each number.
fn invented(at: usize) -> String {
    const FAMILY: [&str; 12] = [
        "김", "이", "박", "최", "정", "강", "조", "윤", "장", "임", "한", "오",
    ];
    const FIRST: [&str; 10] = ["하", "서", "도", "지", "예", "민", "유", "가", "나", "소"];
    const SECOND: [&str; 10] = ["늘", "준", "윤", "람", "린", "솔", "온", "결", "율", "빈"];
    let pick = |from: &'static [&'static str], at: usize| from[at % from.len()];
    [
        pick(&FAMILY, at),
        pick(&FIRST, at / 12),
        pick(&SECOND, at / 7),
    ]
    .concat()
}

/// `classes` of `pupils` each, and the names of `files` files in the forms that pupils use.
fn school(classes: u8, pupils: u16, files: usize) -> (Roster, Vec<String>) {
    let mut roster = Roster::default();
    let mut at = 0;
    for room in 1..=classes {
        let names: Vec<String> = (0..pupils)
            .map(|of| invented(at + usize::from(of)))
            .collect();
        at += usize::from(pupils);
        let pupils: Vec<(u16, &str)> = (1..).zip(names.iter().map(String::as_str)).collect();
        roster.add(draft(3, room, &pupils)).expect("room");
    }
    let all: Vec<(u8, u16, String)> = roster
        .classes
        .iter()
        .flat_map(|class| {
            let pupils = class.pupils.iter();
            pupils.map(|pupil| {
                let room = class.room.expect("a room");
                (room, pupil.number.expect("a number"), pupil.name.clone())
            })
        })
        .collect();
    let names = (0..files).map(|file| {
        let (room, number, name) = &all[file % all.len()];
        match file % 8 {
            0 => format!("{number} {name}.hwp"),
            1 => format!("3-{room}-{number} {name} 독서감상문.hwp"),
            2 => format!("[국어]독서감상문-{name} ({file}).hwpx"),
            3 => format!("KakaoTalk_20270302_{file:09}.jpg"),
            4 => format!("3{room:02}{number:02}_과제.pdf"),
            5 => format!(
                "{}이꺼 최종 진짜최종.pptx",
                name.chars().skip(1).collect::<String>()
            ),
            6 => format!("제목 없는 문서 {file} 여러 낱말이 있는 긴 이름의 파일입니다.docx"),
            _ => format!("{name}독서록_{}.jpg", file % 9),
        }
    });
    (roster, names.collect())
}

/// The time of a [`Matcher`], of all files and of the [`tally`].
fn time(classes: u8, pupils: u16, files: usize) -> Duration {
    let (roster, names) = school(classes, pupils, files);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // The first one reads the words.
    let _ = matcher(&roster).file("x", None);
    let start = Instant::now();
    let chosen = best_class(&roster.classes, &names);
    let matcher = matcher(&roster);
    let fits: Vec<Fit> = names.iter().map(|name| matcher.file(name, None)).collect();
    let classes: Vec<&Class> = roster.classes.iter().collect();
    let tally = tally(&classes, &fits, &Settled::default());
    let time = start.elapsed();
    assert!(chosen.is_some());
    assert_eq!(
        tally.lines.len(),
        classes
            .iter()
            .map(|class| class.pupils.len())
            .sum::<usize>()
    );
    time
}

/// Run by hand, in a release build: the times depend on the computer.
/// `cargo test -p rf-roster --release -- --ignored --nocapture how_long_the_matching`.
#[test]
#[ignore = "measures, and decides nothing"]
fn how_long_the_matching_takes() {
    for (classes, pupils, files) in [
        (1, 40, 2_000),
        (10, 40, 2_000),
        (10, 30, 20_000),
        (50, 30, 20_000),
    ] {
        let times = (0..7).map(|_| time(classes, pupils, files));
        let best = times.min().expect("a time");
        println!("{classes} classes of {pupils}, {files} files: {best:?}");
    }
}

#[test]
fn a_large_school_gets_its_answers() {
    let (roster, names) = school(10, 30, 2_000);
    let matcher = matcher(&roster);
    let of = |kind: usize| {
        let names = names.iter().skip(kind).step_by(8);
        let fits = names.map(|name| matcher.file(name, None));
        fits.collect::<Vec<Fit>>()
    };
    // The invented names of two classes are sometimes the same, and then only the number tells.
    assert!(of(1).iter().all(|fit| matches!(fit, Fit::Sure { .. })));
    assert!(of(4).iter().all(|fit| matches!(fit, Fit::Sure { .. })));
    assert!(of(3).iter().all(|fit| *fit == Fit::Nobody));
    assert!(of(6).iter().all(|fit| *fit == Fit::Nobody));
    assert!(of(7).iter().all(|fit| *fit != Fit::Nobody));
    let id: Option<ClassId> = best_class(&roster.classes, &[]);
    assert_eq!(id, None);
}
