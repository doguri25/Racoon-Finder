//! What is read from a class list that was pasted, and what is left out of it. All names, numbers and
//! addresses are invented.

use std::fmt::Write as _;

use proptest::prelude::*;
use rf_roster::paste::{self, Drafts, NoTable, Role, Row, Skipped, Table, read, read_cells};

/// Names of nobody, as many as a test wants.
const NAMES: [&str; 12] = [
    "김하늘",
    "이바다",
    "최솔",
    "한별",
    "김민수",
    "남궁하늘",
    "박가람",
    "정다운",
    "윤슬기",
    "서누리",
    "조은결",
    "임하람",
];

fn table(text: &str) -> Table {
    read(text).expect("a table")
}

fn drafts(text: &str) -> Drafts {
    table(text).drafts()
}

/// The numbers and names of all classes, one after the other.
fn pairs(drafts: &Drafts) -> Vec<(Option<u16>, &str)> {
    let pupils = drafts.classes.iter().flat_map(|class| &class.pupils);
    pupils
        .map(|pupil| (pupil.number, pupil.name.as_str()))
        .collect()
}

/// [`pairs`] of pupils who all have a number.
fn numbered(text: &str) -> Vec<(u16, String)> {
    let drafts = drafts(text);
    let pairs = pairs(&drafts).into_iter();
    pairs
        .map(|(number, name)| (number.expect("a number"), name.to_owned()))
        .collect()
}

fn of(expected: &[(u16, &str)]) -> Vec<(u16, String)> {
    let expected = expected.iter();
    expected
        .map(|(number, name)| (*number, (*name).to_owned()))
        .collect()
}

fn skipped(table: &Table) -> Vec<Option<Skipped>> {
    table.rows.iter().map(|row| row.skipped).collect()
}

/// Every text of the drafts in one.
fn all_of(drafts: &Drafts) -> String {
    let mut all = String::new();
    for class in &drafts.classes {
        writeln!(all, "{} {:?} {:?}", class.name, class.grade, class.room).expect("a line");
        for pupil in &class.pupils {
            writeln!(all, "{:?} {} {}", pupil.number, pupil.name, pupil.note).expect("a line");
        }
    }
    all
}

#[test]
fn a_plain_paste_is_number_and_name() {
    let table = table("1\t김하늘\r\n2\t이바다\r\n3\t최솔\r\n");
    assert_eq!(table.roles, [Role::Number, Role::Name]);
    assert_eq!(skipped(&table), [None, None, None]);
    let drafts = table.drafts();
    assert_eq!(
        pairs(&drafts),
        [(Some(1), "김하늘"), (Some(2), "이바다"), (Some(3), "최솔")]
    );
    assert!(!drafts.numbers_made);
    assert_eq!(drafts.twice, []);
    assert_eq!(drafts.classes.len(), 1);
    // Nothing says which class it is.
    assert_eq!(drafts.classes[0].name, "");
}

#[test]
fn one_pupil_is_a_table_too() {
    assert_eq!(numbered("7\t김하늘"), of(&[(7, "김하늘")]));
    assert_eq!(numbered("7 김하늘"), of(&[(7, "김하늘")]));
    assert_eq!(numbered("7\n김하늘\n"), of(&[(7, "김하늘")]));
}

#[test]
fn a_head_with_spaces_in_its_words_is_known() {
    let table = table("번 호\t성  명\t성 별\t비　고\n1\t김하늘\t남\t\n2\t이바다\t여\t전입\n");
    assert_eq!(
        table.roles,
        [Role::Number, Role::Name, Role::None, Role::Note]
    );
    assert_eq!(table.rows[0].skipped, Some(Skipped::Head));
    assert_eq!(pairs(&table.drafts()).len(), 2);
    for (number, name) in [
        ("출석번호", "이름"),
        ("No.", "학생 이름"),
        ("순", "학생명"),
        ("연번", "성명(한글)"),
        ("번호*", "NAME"),
    ] {
        let text = format!("{name}\t{number}\n김하늘\t3\n이바다\t1\n최솔\t2\n");
        let got = drafts(&text);
        assert_eq!(pairs(&got)[0], (Some(3), "김하늘"), "{number} {name}");
    }
}

#[test]
fn a_number_of_the_list_gives_way_to_the_number_of_the_class() {
    let text = "연번\t학년\t반\t번호\t이름\n101\t3\t4\t1\t김하늘\n102\t3\t4\t2\t이바다\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (2, "이바다")]));
    // Without heads it is the one beside the names.
    let text = "1\t3\t1\t1\t김하늘\n2\t3\t1\t2\t이바다\n3\t3\t1\t3\t최솔\n4\t3\t2\t1\t한별\n\
                5\t3\t2\t2\t김민수\n6\t3\t2\t3\t박가람\n";
    let got = drafts(text);
    assert_eq!(got.classes.len(), 2);
    assert_eq!(got.classes[1].pupils[2].number, Some(3));
    // The word that says more counts, wherever it stands.
    for text in [
        "번호\t반\t출석번호\t이름\n1\t1\t1\t김하늘\n2\t1\t2\t이바다\n3\t2\t1\t최솔\n",
        "출석번호\t반\t번호\t이름\n1\t1\t1\t김하늘\n2\t1\t2\t이바다\n1\t2\t3\t최솔\n",
    ] {
        assert_eq!(
            numbered(text),
            of(&[(1, "김하늘"), (2, "이바다"), (1, "최솔")]),
            "{text}"
        );
    }
}

#[test]
fn a_number_of_the_list_gives_way_to_the_school_number() {
    for text in [
        "연번\t학번\t이름\n1\t30101\t김하늘\n2\t30102\t이바다\n3\t30201\t최솔\n4\t30202\t한별\n",
        "번호\t학번\t이름\n1\t30101\t김하늘\n2\t30102\t이바다\n3\t30201\t최솔\n4\t30202\t한별\n",
        "순\t이름\t학번\n1\t김하늘\t3101\n2\t이바다\t3102\n3\t최솔\t3201\n4\t한별\t3202\n",
        "1\t30101\t김하늘\n2\t30102\t이바다\n3\t30201\t최솔\n4\t30202\t한별\n",
        "1 30101 김하늘\n2 30102 이바다\n3 30201 최솔\n4 30202 한별\n",
    ] {
        let got = drafts(text);
        let expected = [
            (Some(1), "김하늘"),
            (Some(2), "이바다"),
            (Some(1), "최솔"),
            (Some(2), "한별"),
        ];
        assert_eq!(pairs(&got), expected, "{text}");
        let names: Vec<_> = got.classes.iter().map(|class| &class.name).collect();
        assert_eq!(names, ["3학년 1반", "3학년 2반"], "{text}");
    }
    // A number that is missing in the class is none of the list, and a place that waits is as empty as it
    // was. Of one who has no school number the class is not known, and so neither is the number in it.
    let text = "No\t학번\t이름\n1\t30201\t김하늘\n2\t30203\t이바다\n3\t\t최솔\n4\t\t\n";
    let table = table(text);
    assert_eq!(
        table.roles,
        [Role::None, Role::SchoolNumber, Role::Name],
        "what counts is what the table says"
    );
    assert_eq!(table.rows[4].skipped, Some(Skipped::Empty));
    let got = table.drafts();
    assert_eq!(got.classes[0].pupils[1].number, Some(3));
    assert_eq!(got.classes.len(), 2);
    assert_eq!(got.classes[1].name, "");
    assert_eq!(got.classes[1].pupils[0].name, "최솔");
    assert!(got.numbers_made);
}

#[test]
fn a_number_beside_a_school_number_that_says_no_other_stays() {
    // Both are the same, and the one stands in for the other.
    let text = "번호\t학번\t이름\n1\t30201\t김하늘\n2\t30202\t이바다\n3\t\t최솔\n";
    let numbers: Vec<_> = numbered(text).iter().map(|(number, _)| *number).collect();
    assert_eq!(numbers, [1, 2, 3]);
    // One that is no grade, room and number.
    let text = "연번\t학번\t이름\n1\t2027000215\t김하늘\n2\t2027000216\t이바다\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (2, "이바다")]));
    // Those of the year before, beside the class of today.
    for text in [
        "3\t2\t1\t20107\t김하늘\n3\t2\t2\t20311\t이바다\n3\t2\t3\t20102\t최솔\n",
        "학년\t반\t번호\t학번\t이름\n3\t2\t1\t20107\t김하늘\n3\t2\t2\t20311\t이바다\n3\t2\t3\t20102\t최솔\n",
    ] {
        let got = drafts(text);
        assert_eq!(got.classes.len(), 1, "{text}");
        assert_eq!(got.classes[0].name, "3학년 2반", "{text}");
        assert_eq!(
            pairs(&got),
            [(Some(1), "김하늘"), (Some(2), "이바다"), (Some(3), "최솔")],
            "{text}"
        );
    }
}

#[test]
fn title_rows_are_passed_over_and_tell_the_class() {
    let text = "가나초등학교\t\t\n2027학년도 3학년 2반 명렬표\t\t\n(담임: 정다운)\t\t\n\
                번호\t이름\t비고\n1\t김하늘\t\n2\t이바다\t\n";
    let table = table(text);
    assert_eq!(
        skipped(&table)[..4],
        [
            Some(Skipped::Title),
            Some(Skipped::Title),
            Some(Skipped::Total),
            Some(Skipped::Head)
        ]
    );
    let class = &table.drafts().classes[0];
    assert_eq!(
        (class.name.as_str(), class.grade, class.room),
        ("2027 3학년 2반", Some(3), Some(2))
    );
    assert_eq!(table.title.as_deref(), Some("2027 3학년 2반"));
    for (title, name) in [
        ("3 학년  2 반", "3학년 2반"),
        ("3-2 명단", "3학년 2반"),
        ("2027. 3. 2. 현재 3학년 2반", "2027 3학년 2반"),
        ("2027.3.2. ~ 2027.12.31. 3학년 2반", "2027 3학년 2반"),
        ("햇살반 명렬표", "햇살반"),
        ("과학 동아리 명단 (지도교사 정다운)", "과학 동아리"),
        ("3학년 명단 문의 010-0000-1234", ""),
    ] {
        let got = drafts(&format!("{title}\t\n1\t김하늘\n2\t이바다\n"));
        assert_eq!(got.classes[0].name, name, "{title}");
        assert_eq!(got.classes[0].pupils.len(), 2, "{title}");
    }
}

#[test]
fn the_name_of_a_pupil_is_no_name_of_a_class() {
    // The number of the first one was forgotten.
    let got = drafts("\t김하늘\n2\t이바다\n3\t최솔\n");
    assert!(!got.classes[0].name.contains("김하늘"));
    let got = drafts("번호\t이름\n\t김하늘\n2\t이바다\n3\t최솔\n");
    assert_eq!(pairs(&got).len(), 3);
    assert_eq!(pairs(&got)[0], (None, "김하늘"));
    assert!(!got.numbers_made);
}

#[test]
fn two_blocks_side_by_side_are_read_one_after_the_other() {
    let expected = of(&[(1, "김하늘"), (2, "이바다"), (16, "최솔"), (17, "한별")]);
    let plain = "1\t김하늘\t\t16\t최솔\n2\t이바다\t\t17\t한별\n";
    assert_eq!(numbered(plain), expected);
    let head = "번호\t이름\t\t번호\t이름\n1\t김하늘\t\t16\t최솔\n2\t이바다\t\t17\t한별\n";
    assert_eq!(numbered(head), expected);
    assert_eq!(table(head).roles, [Role::Number, Role::Name]);
    let wider = "번호\t성명\t성별\t비고\t번호\t성명\t성별\t비고\n\
                 1\t김하늘\t남\t\t16\t최솔\t여\t\n2\t이바다\t여\t\t17\t한별\t남\t전출\n";
    assert_eq!(numbered(wider), expected);
    assert!(drafts(wider).classes[0].pupils[3].left);
    // The second one is shorter, and its last places wait for pupils to come.
    let short = "번호\t이름\t번호\t이름\n1\t김하늘\t3\t최솔\n2\t이바다\t4\t\n";
    assert_eq!(
        numbered(short),
        of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")])
    );
    // Each number and name in one cell.
    let joined = "1. 김하늘\t16. 최솔\n2. 이바다\t17. 한별\n";
    assert_eq!(numbered(joined), expected);
}

#[test]
fn a_block_on_the_right_hides_no_contacts() {
    let text = "번호\t이름\t비고\t번호\t이름\t연락처\n1\t김하늘\t\t3\t최솔\t010-0000-1234\n\
                2\t이바다\t\t4\t한별\t010-0000-1235\n";
    let table = table(text);
    assert_eq!(table.roles, [Role::Number, Role::Name, Role::Private]);
    assert!(!all_of(&table.drafts()).contains("0000"));
}

#[test]
fn boys_left_and_girls_right_have_their_numbers_twice() {
    let got = drafts("남\t\t여\t\n1\t김하늘\t1\t이바다\n2\t최솔\t2\t한별\n");
    assert_eq!(pairs(&got).len(), 4);
    assert_eq!(got.twice, [(0, 1), (0, 2)]);
}

#[test]
fn one_cell_with_number_and_name_is_split() {
    let expected = of(&[(1, "김하늘"), (2, "이바다"), (15, "최솔")]);
    for text in [
        "1. 김하늘\n2. 이바다\n15. 최솔",
        "1번 김하늘\n2번 이바다\n15번 최솔",
        "1번김하늘\n2번이바다\n15번최솔",
        "01 김하늘\n02 이바다\n15 최솔",
        "1김하늘\n2이바다\n15최솔",
        "(1) 김하늘\n(2) 이바다\n(15) 최솔",
        "1) 김하늘\n\n2) 이바다\n\n15) 최솔\n\n",
        "1_김하늘\n2_이바다\n15_최솔",
        "- 1. 김하늘\n- 2. 이바다\n- 15. 최솔",
        "> 1 김하늘\n> 2 이바다\n> 15 최솔",
        "１．김하늘\n２．이바다\n１５．최솔",
        "1.김하늘\t남\n2.이바다\t여\n15.최솔\t남",
        "번호 이름\n1 김하늘\n2 이바다\n15 최솔",
    ] {
        assert_eq!(numbered(text), expected, "{text}");
    }
}

#[test]
fn lines_with_more_than_number_and_name_are_read() {
    // As a PDF gives them.
    let text = "3학년 2반 명렬표\n번호 이름 성별 보호자 연락처\n1 김하늘 남 010-0000-1234\n\
                2 이바다 여 010-0000-1235\n3 최 솔 여 010-0000-1236\n";
    let table = table(text);
    let got = table.drafts();
    assert_eq!(
        pairs(&got),
        [(Some(1), "김하늘"), (Some(2), "이바다"), (Some(3), "최솔")]
    );
    assert!(table.roles.contains(&Role::Private));
    assert_eq!(got.classes[0].name, "3학년 2반");
    let text = "3 2 15 김하늘\n3 2 16 이바다\n3 2 17 최솔\n";
    let got = drafts(text);
    assert_eq!(pairs(&got)[0], (Some(15), "김하늘"));
    assert_eq!(got.classes[0].name, "3학년 2반");
    let got = drafts("3학년 2반 15번 김하늘\n3학년 2반 16번 이바다\n");
    assert_eq!(pairs(&got)[1], (Some(16), "이바다"));
    assert_eq!(got.classes[0].name, "3학년 2반");
    let got = drafts("3-2-15 김하늘\n3-2-16 이바다\n");
    assert_eq!(pairs(&got)[1], (Some(16), "이바다"));
    assert_eq!(
        (got.classes[0].grade, got.classes[0].room),
        (Some(3), Some(2))
    );
    let got = drafts("1 김하늘\n2 이바다 전출\n3 최솔\n");
    assert!(got.classes[0].pupils[1].left);
}

#[test]
fn words_around_the_name_in_a_line_are_no_part_of_it() {
    let expected = of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔"), (4, "한별")]);
    for text in [
        // The sex before the name.
        "1 남 김하늘\n2 여 이바다\n3 여 최솔\n4 남 한별\n",
        "1번 남자 김하늘\n2번 여자 이 바다\n3번 여자 최 솔\n4번 남자 한별\n",
        "번호 성별 이름\n1 남 김하늘\n2 여 이바다\n3 여 최솔\n4 남 한별\n",
        "번호 성별 이름 비고\n1 남 김하늘\n2 여 이바다 전입\n3 여 최솔\n4 남 한별\n",
        // A word between the name and the sex.
        "1 김하늘 가나초 남\n2 이바다 다라초 여\n3 최 솔 가나초 여\n4 한별 가나초 남\n",
        "번호 이름 학교 성별\n1 김하늘 가나초 남\n2 이바다 다라초 여\n3 최솔 가나초 여\n4 한별 가나초 남\n",
    ] {
        assert_eq!(numbered(text), expected, "{text}");
    }
    // `남` is a family name too, and a name may have many words.
    for text in [
        "1 김 하늘\n2 남 바다\n3 최 솔\n",
        "1 김 하늘\n2 남 바다\n3 여 솔\n",
        "1 남 하늘\n2 남 바다\n3 여 솔\n",
        "1 김 하늘 남\n2 남 바다 여\n3 여 솔 여\n",
        "1 남 하늘 남\n2 남 바다 여\n3 여 솔 여\n",
        "1 남 가람솔 남\n2 남 바다 여\n3 여 솔 여\n",
    ] {
        assert_eq!(numbered(text)[1], (2, "남바다".to_owned()), "{text}");
    }
    let text = "1 김하늘 가나초 남\n2 이바다 다라초 여\n3 하늘 존 스미스 가나초 남\n";
    assert_eq!(numbered(text)[2], (3, "하늘 존 스미스".to_owned()));
    let text = "1 김하늘 남\n2 이바다 여\n3 최솔 여\n4 한별 남\n5 응우옌 티 바다 여\n6 하늘 존 스미스 남\n";
    assert_eq!(numbered(text)[4], (5, "응우옌 티 바다".to_owned()));
    // A word of the heads in a note makes no heads of a pupil.
    let text = "30201 김하늘 전입\n30202 이바다 이름 변경\n30203 최솔 전입\n";
    assert_eq!(
        numbered(text),
        of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")])
    );
    // Half of a name is no name: of these it is not known where they end.
    let text = "1 응우옌 바다 여\n2 올레그 하늘 남\n3 무함마드 솔 남\n";
    assert_eq!(read(text).err(), Some(NoTable::Nothing));
}

#[test]
fn names_typed_with_commas_are_a_list() {
    let expected = of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")]);
    for text in [
        "1 김하늘, 2 이바다, 3 최솔",
        "1.김하늘 2.이바다 3.최솔",
        "1,김하늘\n2,이바다\n3,최솔",
        "번호,이름,성별\n1,김하늘,남\n2,이바다,여\n3,최솔,여",
        "\"번호\",\"이름\"\n\"1\",\"김하늘\"\n\"2\",\"이바다\"\n\"3\",\"최솔\"",
        "| 번호 | 이름 |\n|---|---|\n| 1 | 김하늘 |\n| 2 | 이바다 |\n| 3 | 최솔 |",
    ] {
        assert_eq!(numbered(text), expected, "{text}");
    }
    for text in [
        "김하늘, 이바다, 최솔",
        "김하늘/이바다/최솔",
        "김하늘、이바다、최솔",
        "김하늘,\n이바다,\n최솔",
    ] {
        let got = drafts(text);
        assert!(got.numbers_made, "{text}");
        assert_eq!(pairs(&got).len(), 3, "{text}");
        assert_eq!(pairs(&got)[2], (Some(3), "최솔"), "{text}");
    }
}

#[test]
fn names_alone_get_numbers_and_say_so() {
    let got = drafts("김하늘\n이바다\n최솔\n");
    assert!(got.numbers_made);
    assert_eq!(
        pairs(&got),
        [(Some(1), "김하늘"), (Some(2), "이바다"), (Some(3), "최솔")]
    );
    // A head, a title and what stands below are no pupils.
    let got = drafts("3학년 2반\n이름\n김하늘\n이바다\n계 2명\n");
    assert_eq!(pairs(&got), [(Some(1), "김하늘"), (Some(2), "이바다")]);
    assert_eq!(got.classes[0].name, "3학년 2반");
    let got = drafts("햇살반\n김하늘\n이바다\n");
    assert_eq!(pairs(&got).len(), 2);
    assert_eq!(got.classes[0].name, "햇살반");
    // A column of numbers without one in it is none.
    let got = drafts("번호\t이름\n\t김하늘\n\t이바다\n");
    assert!(got.numbers_made);
}

#[test]
fn a_number_without_a_name_is_an_empty_place() {
    for nobody in ["", "-", "결번", "(결번)", "전출", "."] {
        let text = format!("1\t김하늘\n2\t{nobody}\n3\t최솔\n");
        let table = table(&text);
        assert_eq!(
            skipped(&table),
            [None, Some(Skipped::Empty), None],
            "{nobody}"
        );
        assert_eq!(
            numbered(&text),
            of(&[(1, "김하늘"), (3, "최솔")]),
            "{nobody}"
        );
    }
    // Places waiting at the end of a printed sheet, and a place with a sign of one who was there.
    let table = table("번호\t이름\t성별\n1\t김하늘\t남\n2\t\t여\n3\t최솔\t남\n4\t\t\n5\t\t\n");
    assert_eq!(
        skipped(&table)[2..],
        [
            Some(Skipped::Empty),
            None,
            Some(Skipped::Empty),
            Some(Skipped::Empty)
        ]
    );
}

#[test]
fn numbers_are_never_changed() {
    let text = "번호\t이름\n3\t김하늘\n7\t이바다\n51\t최솔\n";
    assert_eq!(
        numbered(text),
        of(&[(3, "김하늘"), (7, "이바다"), (51, "최솔")])
    );
    // Written in other ways they are the same numbers.
    let text = "번호\t이름\n3.0\t김하늘\n07\t이바다\n５１번\t최솔\n";
    assert_eq!(
        numbered(text),
        of(&[(3, "김하늘"), (7, "이바다"), (51, "최솔")])
    );
}

#[test]
fn no_other_number_becomes_one() {
    for other in [
        "0",
        "1.5",
        "-",
        "2027",
        "010",
        "1/2",
        "99999999999999999999",
        "3개",
    ] {
        let text = format!("번호\t이름\t비고\n{other}\t김하늘\t\n2\t이바다\t\n3\t최솔\t\n");
        let got = drafts(&text);
        let of_first = pairs(&got)
            .iter()
            .find(|(_, name)| *name == "김하늘")
            .and_then(|(number, _)| *number);
        // `010` is ten with a nought too many.
        let expected = (other == "010").then_some(10);
        assert_eq!(of_first, expected, "{other}");
    }
}

#[test]
fn totals_are_no_pupils() {
    for total in [
        "계\t30",
        "재적\t30",
        "합 계\t30명",
        "\t계\t30",
        "남 15 여 15\t",
        "총원: 30명\t",
        "담임\t정다운",
        "\t담임 정다운",
        "작성자: 정다운\t",
    ] {
        let text = format!("번호\t이름\t성별\n1\t김하늘\t남\n2\t이바다\t여\n{total}\n");
        let table = table(&text);
        assert_eq!(table.rows[3].skipped, Some(Skipped::Total), "{total}");
        assert_eq!(numbered(&text).len(), 2, "{total}");
    }
    let got = drafts("김하늘\n이바다\n계 30\n재적 30\n이상\n");
    assert_eq!(pairs(&got).len(), 2);
}

#[test]
fn what_is_no_name_is_told() {
    let text = "번호\t이름\n1\t김하늘\n2\t010-0000-1234\n3\t최솔\n\
                ※ 개인정보가 들어 있으니 밖으로 내보내지 마세요.\t\n교장\t정다운\n";
    let table = table(text);
    assert_eq!(
        skipped(&table)[2..],
        [
            Some(Skipped::NoName),
            None,
            Some(Skipped::NoName),
            Some(Skipped::Total)
        ]
    );
}

#[test]
fn a_number_twice_is_told() {
    let got = drafts("1\t김하늘\n2\t이바다\n2\t최솔\n3\t한별\n3\t김민수\n3\t박가람\n");
    assert_eq!(got.twice, [(0, 2), (0, 3)]);
    assert_eq!(pairs(&got).len(), 6);
    // Each class has its own.
    let got = drafts("반\t번호\t이름\n1\t1\t김하늘\n2\t1\t이바다\n2\t1\t최솔\n");
    assert_eq!(got.twice, [(1, 1)]);
}

#[test]
fn a_room_column_makes_several_classes() {
    let text =
        "학년\t반\t번호\t이름\n3\t1\t1\t김하늘\n3\t1\t2\t이바다\n3\t2\t1\t최솔\n3\t2\t2\t한별\n";
    let got = drafts(text);
    let classes = got.classes.iter();
    let classes: Vec<_> = classes
        .map(|class| (class.name.as_str(), class.grade, class.room))
        .collect();
    assert_eq!(
        classes,
        [
            ("3학년 1반", Some(3), Some(1)),
            ("3학년 2반", Some(3), Some(2))
        ]
    );
    assert_eq!(got.twice, []);
    // Without heads, with the words in the cells, and with the class written once for all of it.
    for text in [
        "3\t1\t1\t김하늘\n3\t1\t2\t이바다\n3\t2\t1\t최솔\n3\t2\t2\t한별\n",
        "3학년\t1반\t1번\t김하늘\n3학년\t1반\t2번\t이바다\n3학년\t2반\t1번\t최솔\n3학년\t2반\t2번\t한별\n",
        "학년\t반\t번호\t이름\n3\t1\t1\t김하늘\n\t\t2\t이바다\n\t2\t1\t최솔\n\t\t2\t한별\n",
        "학년-반\t번호\t이름\n3-1\t1\t김하늘\n3-1\t2\t이바다\n3-2\t1\t최솔\n3-2\t2\t한별\n",
    ] {
        let got = drafts(text);
        let names: Vec<_> = got.classes.iter().map(|class| &class.name).collect();
        assert_eq!(names, ["3학년 1반", "3학년 2반"], "{text}");
        assert_eq!(pairs(&got)[3], (Some(2), "한별"), "{text}");
    }
    let got = drafts(
        "2027학년도 3학년 명단\t\t\n반\t번호\t이름\n햇살\t1\t김하늘\n햇살\t2\t이바다\n가람반\t1\t최솔\n",
    );
    let classes: Vec<_> = got
        .classes
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    assert_eq!(classes, ["2027 3학년 햇살반", "2027 3학년 가람반"]);
    assert_eq!(got.classes[0].room, None);
}

#[test]
fn a_class_below_another_is_a_class_of_its_own() {
    let text = "2027학년도 3학년 1반\t\n번호\t이름\n1\t김하늘\n2\t이바다\n계\t2\n\n\
                3학년 2반\t\n번호\t이름\n1\t최솔\n2\t한별\n계\t2\n";
    let got = drafts(text);
    let names: Vec<_> = got.classes.iter().map(|class| &class.name).collect();
    assert_eq!(names, ["2027 3학년 1반", "2027 3학년 2반"]);
    assert_eq!(got.twice, []);
    // Beside one another, each below its own title.
    let text = "3학년 1반\t\t\t3학년 2반\t\n번호\t이름\t\t번호\t이름\n1\t김하늘\t\t1\t최솔\n2\t이바다\t\t2\t한별\n";
    let got = drafts(text);
    let names: Vec<_> = got.classes.iter().map(|class| &class.name).collect();
    assert_eq!(names, ["3학년 1반", "3학년 2반"]);
    assert_eq!(pairs(&got)[2], (Some(1), "최솔"));
}

#[test]
fn a_school_number_gives_grade_room_and_number() {
    let got = drafts("학번\t이름\n30215\t김하늘\n30216\t이바다\n30301\t최솔\n");
    let classes = got.classes.iter();
    let classes: Vec<_> = classes
        .map(|class| (class.grade, class.room, class.pupils.len()))
        .collect();
    assert_eq!(classes, [(Some(3), Some(2), 2), (Some(3), Some(3), 1)]);
    assert_eq!(pairs(&got)[0], (Some(15), "김하늘"));
    for text in [
        "30215\t김하늘\n30216\t이바다\n30217\t최솔\n",
        "번호\t이름\n30215\t김하늘\n30216\t이바다\n30217\t최솔\n",
        "30215 김하늘\n30216 이바다\n30217 최솔\n",
        "학번\t이름\n3215\t김하늘\n3216\t이바다\n3217\t최솔\n",
        "학번\t이름\n3-2-15\t김하늘\n3-2-16\t이바다\n3-2-17\t최솔\n",
        "30215\n김하늘\n30216\n이바다\n30217\n최솔\n",
    ] {
        let got = drafts(text);
        assert_eq!(pairs(&got)[2], (Some(17), "최솔"), "{text}");
        assert_eq!(got.classes[0].name, "3학년 2반", "{text}");
    }
    // A longer one, as of a university, says nothing.
    let got = drafts("학번\t이름\n2027000215\t김하늘\n2027000216\t이바다\n");
    assert!(got.numbers_made);
}

/// A list with everything in it that is nobody's business.
const PRIVATE: &str = "번호\t이름\t보호자 성명\t비고\t휴대폰\t집 전화\t주소\t생년월일\t주민등록번호\tE-mail\t아이디\n\
    1\t김하늘\t김어른\t모 010-0000-1234\t010-0000-1234\t031-000-1234\t가나시 다라로 12-3\t2018.03.05\t180305-3000002\thaneul@example.com\thaneul27\n\
    2\t이바다\t이어른\t\t01000001235\t000-1235\t가나시 마바구 사아동 101동 202호\t18.04.06\t180406-4******\tbada@example.com\tbada27\n\
    3\t최솔\t최어른\t전입 (2027.03.02.)\t10-0000-1236\t\t가나시 다라로 7\t20180507\t1805073000002\tsol@example.com\tsol27\n\
    4\t한별\t한어른\t\t\t\t가나아파트 101동 1202호\t18.3.5\t\t\t\n";

/// What of [`PRIVATE`] may be in no draft, whatever anybody chooses for the columns.
const SECRETS: [&str; 16] = [
    "0000",
    "1234",
    "1235",
    "1236",
    "180305",
    "180406",
    "180507",
    "2018",
    "300000",
    "@",
    "example",
    "다라로",
    "마바구",
    "1202",
    "18.3.5",
    "haneul",
];

#[test]
fn contacts_are_private_and_not_in_a_draft() {
    let table = table(PRIVATE);
    assert_eq!(
        table.roles[..4],
        [Role::Number, Role::Name, Role::Private, Role::Note]
    );
    assert!(table.roles[4..].iter().all(|role| *role == Role::Private));
    let got = table.drafts();
    let all = all_of(&got);
    for secret in SECRETS.iter().chain(&["어른"]) {
        assert!(!all.contains(secret), "{secret}");
    }
    assert_eq!(pairs(&got).len(), 4);
    assert_eq!(got.classes[0].pupils[2].note, "전입 (2027.03.02.)");
    // They show in the table, so that one sees what is left out.
    assert_eq!(table.rows[1].cells[4], "010-0000-1234");
}

#[test]
fn contacts_are_known_without_a_head() {
    let body = PRIVATE.split_once('\n').expect("a head").1;
    let table = table(body);
    assert_eq!(table.roles[..2], [Role::Number, Role::Name]);
    for column in [3, 4, 5, 6, 7, 8, 9] {
        assert_eq!(table.roles[column], Role::Private, "{column}");
    }
}

#[test]
fn no_role_chosen_by_hand_lets_a_contact_through() {
    let roles = [
        Role::Number,
        Role::Name,
        Role::Grade,
        Role::Room,
        Role::SchoolNumber,
        Role::Note,
        Role::Private,
        Role::None,
    ];
    let first = table(PRIVATE);
    for role in roles {
        for column in 2..first.roles.len() {
            let mut table = first.clone();
            // The one that had it gives way, so that the cells of `column` are what is read.
            for other in &mut table.roles {
                if *other == role && role != Role::Name {
                    *other = Role::None;
                }
            }
            table.roles[column] = role;
            if role == Role::Name {
                table.roles[1] = Role::None;
            }
            // The login, which is the last of them, is a word like others.
            let all = all_of(&table.drafts());
            for secret in &SECRETS[..15] {
                assert!(!all.contains(secret), "{role:?} {column}: {secret}");
            }
        }
    }
}

#[test]
fn a_contact_beside_the_name_is_cut_off() {
    for cell in [
        "김하늘 010-0000-1234",
        "김하늘(010-0000-1234)",
        "김하늘010-0000-1234",
        "김하늘 haneul@example.com",
        "김하늘 180305-3000002",
        "김하늘\n010 0000 1234",
    ] {
        let got = drafts(&format!("1\t\"{cell}\"\n2\t이바다\n"));
        assert_eq!(pairs(&got)[0], (Some(1), "김하늘"), "{cell}");
        let all = all_of(&got);
        assert!(!all.contains("0000") && !all.contains('@'), "{cell}: {all}");
    }
}

#[test]
fn a_phone_is_known_by_any_signs_between_its_digits() {
    for phone in [
        "010 - 0000 - 1234",
        "010  -  0000  -  1234",
        "010 . 0000 . 1234",
        "010    0000    1234",
        "010_0000_1234",
        "010~0000~1234",
        "010\u{2011}0000\u{2011}1234",
        "010\u{2012}0000\u{2012}1234",
        "010 \u{2013} 0000 \u{2013} 1234",
        "010\u{2014}0000\u{2014}1234",
        "010\u{2212}0000\u{2212}1234",
        "010\u{2500}0000\u{2500}1234",
        "010\u{b7}0000\u{b7}1234",
        // The letter that is where the dash is on a Korean keyboard.
        "010ㅡ0000ㅡ1234",
    ] {
        for text in [
            format!("번호\t이름\t비고\n1\t김하늘\t모 {phone}\n2\t이바다\t\n"),
            format!("1\t김하늘(모 {phone})\n2\t이바다\n"),
            format!("1\t김하늘 {phone}\n2\t이바다\n"),
        ] {
            let got = drafts(&text);
            assert_eq!(pairs(&got)[0], (Some(1), "김하늘"), "{text}");
            assert_eq!(got.classes[0].pupils[0].note, "", "{text}");
        }
    }
    // Days are none, and neither is the time between two.
    for note in [
        "전입 2027.3.2. - 3.5.",
        "체험학습 (2027.03.02. ~ 2027.03.05.)",
        "체험학습 12.20. - 12.31.",
        "전입 2027. 3. 2. 3",
    ] {
        let got = drafts(&format!(
            "번호\t이름\t비고\n1\t김하늘\t{note}\n2\t이바다\t\n"
        ));
        assert_eq!(got.classes[0].pupils[0].note, note);
    }
}

#[test]
fn a_birthday_or_an_address_beside_a_name_is_no_note() {
    for secret in [
        "18.3.5",
        "18.11.2",
        "18. 3. 5.",
        "18.3.5. 생",
        "3월 5일 생",
        "2018년 3월 5일",
        "가나아파트 101동 1202호",
        "가나아파트 101동1202호",
        "가나빌라 나동 102호",
        "가나시 다라로 12",
        "다라로 12-3",
        "다라로 12, 101호",
        "다라길7",
        "다라로 12번길 3",
    ] {
        for text in [
            format!("1\t김하늘({secret})\n2\t이바다\n"),
            format!("1 김하늘({secret})\n2 이바다\n"),
            format!("번호\t이름\t비고\n1\t김하늘\t{secret}\n2\t이바다\t\n"),
        ] {
            let mut table = table(&text);
            // As somebody may choose it for a column that is known to be private.
            if let Some(role) = table.roles.get_mut(2).filter(|_| text.contains("비고")) {
                *role = Role::Note;
            }
            let got = table.drafts();
            assert_eq!(pairs(&got)[0], (Some(1), "김하늘"), "{text}");
            assert_eq!(got.classes[0].pupils[0].note, "", "{text}");
        }
    }
    // What only looks like one.
    for note in [
        "앞으로 3일간 결석",
        "전학으로 3.2. 전입",
        "3모둠",
        "3월 5일 전입",
        "1. 생활 지도",
        "활동 2호",
    ] {
        let got = drafts(&format!(
            "번호\t이름\t비고\n1\t김하늘\t{note}\n2\t이바다\t\n"
        ));
        assert_eq!(got.classes[0].pupils[0].note, note);
    }
    let got = drafts("번호\t이름\t비고\n1\t김하늘\t1. 생활 지도\n2\t이바다\t2. 학습 지도\n");
    assert_eq!(got.classes[0].pupils[1].note, "2. 학습 지도");
    // A name may end like a road, with a mark behind it.
    let text = "1\t김한길2\n2\t김새로 3\n3\t이바다\n";
    assert_eq!(numbered(text)[..2], of(&[(1, "김한길2"), (2, "김새로 3")]));
}

#[test]
fn a_word_of_leaving_makes_no_notes_of_the_names_around_it() {
    for text in [
        "1 김하늘 김어른\n2 이바다 이어른 전출\n3 최솔 최어른\n",
        "1\t김하늘\t김어른\n2\t이바다\t이어른(전출)\n3\t최솔\t최어른\n",
        "1\t김하늘\t김어른\n2\t이바다\t전출\n3\t최솔\t최어른\n",
    ] {
        let table = table(text);
        assert_eq!(
            table.roles,
            [Role::Number, Role::Name, Role::None],
            "{text}"
        );
        let got = table.drafts();
        assert!(!all_of(&got).contains("어른"), "{text}");
        let left = got.classes[0].pupils.iter().map(|pupil| pupil.left);
        assert_eq!(left.collect::<Vec<_>>(), [false, true, false], "{text}");
    }
}

#[test]
fn a_note_of_leaving_marks_the_pupil() {
    let text = "번호\t이름\t비고\n1\t김하늘\t전출 (5.12.)\n2\t이바다\t전입\n3\t최솔\t전 출\n\
                4\t한별\t전입 (전출교: 가나초)\n5\t김민수\t전출 예정\n6\t박가람(전출)\t\n7\t정다운\t자퇴\n";
    let left: Vec<_> = drafts(text).classes.remove(0).pupils;
    let left: Vec<_> = left.iter().filter(|pupil| pupil.left).collect();
    let left: Vec<_> = left.iter().map(|pupil| pupil.name.as_str()).collect();
    assert_eq!(left, ["김하늘", "최솔", "박가람", "정다운"]);
    // Without a head the column is known by the word.
    let table = table("1\t김하늘\t\n2\t이바다\t전출(5/12)\n3\t최솔\t\n");
    assert_eq!(table.roles[2], Role::Note);
    assert_eq!(table.drafts().classes[0].pupils[1].note, "전출(5/12)");
}

#[test]
fn a_quoted_cell_keeps_its_line_end() {
    let text =
        "번호\t이름\t비고\r\n1\t김하늘\t\"전출\r\n(5.12.) \"\"가나\"\"로\"\r\n2\t이바다\t\r\n";
    let table = table(text);
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.rows[1].cells[2], "전출\n(5.12.) \"가나\"로");
    let got = table.drafts();
    assert_eq!(got.classes[0].pupils[0].note, "전출 (5.12.) \"가나\"로");
    assert!(got.classes[0].pupils[0].left);
    // A name over two lines, with the Latin one below it.
    let got = drafts("1\t\"김\n하늘\"\n2\t\"이바다\nLEE BADA\"\n");
    assert_eq!(pairs(&got), [(Some(1), "김하늘"), (Some(2), "이바다")]);
}

#[test]
fn a_quote_without_its_end_swallows_nothing() {
    let got = drafts("1\t\"김하늘\n2\t이바다\n3\t최솔\n");
    assert_eq!(pairs(&got).len(), 3);
    assert_eq!(pairs(&got)[0], (Some(1), "김하늘"));
}

#[test]
fn a_row_of_numbers_over_names_is_no_table() {
    for text in [
        "1\t2\t3\n김하늘\t이바다\t최솔\n",
        "번호\t1\t2\t3\n이름\t김하늘\t이바다\t최솔\n",
        "3 7 9 11\n김하늘 이바다 최솔 한별\n",
        "3학년 2반\t\t\n1\t2\t3\n김하늘\t이바다\t최솔\n4\t5\t6\n한별\t김민수\t박가람\n",
    ] {
        assert_eq!(read(text).err(), Some(NoTable::Nothing), "{text}");
    }
}

#[test]
fn a_text_without_a_name_is_no_table() {
    for text in [
        "",
        "\n\n\t\t\n",
        "1\n2\n3\n",
        "----\n====\n",
        "010-0000-1234",
        "1\t85\t90\n2\t70\t95\n",
    ] {
        assert_eq!(read(text).err(), Some(NoTable::Nothing), "{text}");
    }
    assert_eq!(read_cells(Vec::new()).err(), Some(NoTable::Nothing));
}

#[test]
fn a_table_nobody_understands_is_for_the_person_to_say() {
    // Numbers that jump about beside names and words: what is shown waits for a choice.
    let text = "가\t김하늘은 그림을 잘 그립니다\n나\t이바다는 노래를 잘 부릅니다\n다\t최솔\n";
    let mut table = table(text);
    assert!(!table.roles.contains(&Role::Name));
    assert_eq!(table.drafts().classes.len(), 0);
    table.roles[1] = Role::Name;
    table.sort_out();
    assert_eq!(table.rows[2].skipped, None);
    assert_eq!(pairs(&table.drafts()), [(Some(1), "최솔")]);
}

#[test]
fn a_role_changed_by_hand_is_followed() {
    let mut table = table("번호\t이름\t별명\n1\t김하늘\t구름\n2\t이바다\t파도\n");
    table.roles[1] = Role::None;
    table.roles[2] = Role::Name;
    table.sort_out();
    assert_eq!(
        pairs(&table.drafts()),
        [(Some(1), "구름"), (Some(2), "파도")]
    );
    // A row taken out by hand is out.
    table.rows.remove(1);
    assert_eq!(pairs(&table.drafts()), [(Some(2), "파도")]);
    table.roles[2] = Role::None;
    table.sort_out();
    assert_eq!(table.rows[1].skipped, Some(Skipped::NoName));
}

#[test]
fn names_of_others_in_the_row_are_not_taken() {
    let text = "1\t김하늘\t김어른\n2\t이바다\t이어른\n3\t최솔\t최어른\n";
    let table = table(text);
    assert_eq!(table.roles, [Role::Number, Role::Name, Role::None]);
    let table =
        read("번호\t이름\t영문 이름\t한자 이름\n1\t김하늘\tKIM HANEUL\t金夏\n").expect("a table");
    assert_eq!(
        table.roles,
        [Role::Number, Role::Name, Role::None, Role::None]
    );
}

#[test]
fn heads_over_two_rows_are_heads() {
    let text = "번호\t성명\t보호자\t\t비고\n\t\t부\t모\t\n1\t김하늘\t김어른\t이어른\t\n2\t이바다\t이어른\t최어른\t\n";
    let table = table(text);
    assert_eq!(
        skipped(&table)[..2],
        [Some(Skipped::Head), Some(Skipped::Head)]
    );
    assert_eq!(
        table.roles,
        [
            Role::Number,
            Role::Name,
            Role::Private,
            Role::Private,
            Role::Note
        ]
    );
}

#[test]
fn a_small_table_of_something_else_above_the_list_is_not_the_list() {
    for above in [
        "학년\t반\t담임\n3\t2\t정다운\n\n",
        "반\t담임\t\n2\t정다운\t\n",
    ] {
        let text = format!("{above}번호\t성명\t비고\n1\t김하늘\t\n2\t이바다\t전입\n");
        let table = table(&text);
        assert_eq!(
            table.roles,
            [Role::Number, Role::Name, Role::Note],
            "{text}"
        );
        assert_eq!(table.rows[1].skipped, Some(Skipped::NoName), "{text}");
        let got = table.drafts();
        assert_eq!(pairs(&got), [(Some(1), "김하늘"), (Some(2), "이바다")]);
        assert_eq!(got.classes[0].pupils[1].note, "전입");
    }
    // The heads of a second page, and pupils above the first heads.
    let text = "1\t김하늘\n2\t이바다\n번호\t이름\n3\t최솔\n번호\t이름\n4\t한별\n";
    assert_eq!(numbered(text).len(), 4);
}

#[test]
fn more_pupils_than_there_are_numbers_get_none_twice() {
    let row = Row {
        cells: vec!["김하늘".to_owned()],
        skipped: None,
    };
    let table = Table {
        rows: vec![row; 70_000],
        roles: vec![Role::Name],
        title: None,
    };
    let got = table.drafts();
    assert!(got.numbers_made);
    assert_eq!(got.twice, []);
    let pupils = &got.classes[0].pupils;
    assert_eq!(pupils.len(), 70_000);
    assert_eq!(pupils[65_534].number, Some(u16::MAX));
    assert_eq!(pupils[65_535].number, None);
}

#[test]
fn a_paste_of_two_mebibytes_is_not_read() {
    let line = "1\t김하늘\n";
    let text = line.repeat((2 << 20) / line.len() + 1);
    assert_eq!(read(&text).err(), Some(NoTable::TooMuch));
    let cells = vec![vec!["가".repeat(1 << 10)]; 1 << 10];
    assert_eq!(read_cells(cells).err(), Some(NoTable::TooMuch));
}

#[test]
fn a_table_that_would_fill_the_memory_is_not_read() {
    // A long row above many short ones: small as a text, and the square of it as a table.
    let mut text = "가\t".repeat(100_000);
    text += &"\n1".repeat(200_000);
    assert_eq!(read(&text).err(), Some(NoTable::TooMuch));
}

/// What has to be looked through again and again, from each place to the end, when it is done badly.
const PARTS: [&str; 33] = [
    "\t",
    "\n",
    "\r",
    "\"",
    "\"\t",
    "\"\"\t",
    "\t\"",
    "\"가\n",
    "1\n",
    "김하늘\n",
    "1\n김하늘\n\n",
    "1 ",
    "김 ",
    "1,",
    "김하늘,",
    "(",
    "1. ",
    "3-",
    "계 30\n",
    "1\t김하늘\t",
    "이름\t",
    "번호\t이름\t",
    "이름\n1\n",
    "\u{1112}\u{1161}\u{11ab}",
    "1 김하늘(",
    "101동 ",
    "다라로 ",
    "1 남 ",
    "1 - ",
    "3-1: ",
    "3-1: 김하늘, 이바다\n",
    "학년\t반\n",
    "1 남 김하늘 가나초\n",
];

#[test]
fn a_long_text_of_anything_is_read_to_its_end() {
    for part in PARTS {
        let text = part.repeat((1 << 16) / part.len());
        let classes = read(&text).map_or(0, |table| table.drafts().classes.len());
        assert!(classes <= 1, "{part:?}");
    }
}

#[test]
fn cells_a_line_each_become_rows() {
    let expected = of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")]);
    for text in [
        "1\n김하늘\n2\n이바다\n3\n최솔\n",
        "1\n김하늘\n남\n2\n이바다\n여\n3\n최솔\n여\n",
        "번호\n이름\n1\n김하늘\n2\n이바다\n3\n최솔\n",
        "번호\n이름\n성별\n1\n김하늘\n남\n2\n이바다\n여\n3\n최솔\n여\n",
        "이름\n번호\n김하늘\n1\n이바다\n2\n최솔\n3\n",
        "김하늘\n1\n이바다\n2\n최솔\n3\n",
        "2027학년도 3학년 2반\n번호\n이름\n비고\n1\n김하늘\n\n2\n이바다\n전입\n3\n최솔\n\n",
        "번호\n이름\n비고\n1\n김하늘\n전입\n2\n이바다\n\n3\n최솔",
        "번호\n이름\n성별\n1\n김하늘\n남\n2\n이바다\n여\n3\n최솔\n여\n계\n3\n\n",
        "3\n2\n1\n김하늘\n3\n2\n2\n이바다\n3\n2\n3\n최솔\n",
    ] {
        assert_eq!(numbered(text), expected, "{text}");
    }
    // Words over the columns that nobody knows.
    let text = "번호\n이름\n국어\n수학\n1\n김하늘\n85\n90\n2\n이바다\n90\n70\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (2, "이바다")]));
    let text = "번호\n이름\n역할\n1\n김하늘\n칠판\n2\n이바다\n우유\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (2, "이바다")]));
    let text = "번호\n이름\n1\n김하늘\n2\n\n3\n최솔\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (3, "최솔")]));
    let text = "3학년 2반\n번호\n이름\n번호\n이름\n1\n김하늘\n3\n최솔\n2\n이바다\n4\n한별\n";
    let got = drafts(text);
    assert_eq!(pairs(&got).len(), 4);
    assert_eq!(got.classes[0].name, "3학년 2반");
}

#[test]
fn a_name_with_a_word_of_the_heads_in_it_is_a_name() {
    for name in ["김주민", "주민", "김영문", "이은행", "Ismail Sol"] {
        for text in [
            format!("번호\n이름\n1\n김하늘\n2\n{name}\n3\n최솔\n"),
            format!("1\n김하늘\n2\n{name}\n3\n최솔\n"),
            format!("1\t김하늘\n2\t{name}\n3\t최솔\n"),
        ] {
            assert_eq!(
                numbered(&text),
                of(&[(1, "김하늘"), (2, name), (3, "최솔")]),
                "{text}"
            );
        }
    }
    // The heads themselves are known as before.
    for (head, role) in [
        ("주민등록번호", Role::Private),
        ("주민번호", Role::Private),
        ("E-mail", Role::Private),
        ("Mail", Role::Private),
        ("은행", Role::Private),
        ("은행명", Role::Private),
        ("영문", Role::None),
        ("영문 이름", Role::None),
        ("영문명", Role::None),
        ("이름(영문)", Role::None),
        ("성명 (영문)", Role::None),
    ] {
        let text = format!("번호\t이름\t{head}\n1\t김하늘\t가\n2\t이바다\t나\n");
        assert_eq!(table(&text).roles[1..], [Role::Name, role], "{head}");
    }
}

#[test]
fn cells_that_do_not_fit_together_are_told() {
    let text = "번호\n이름\n1\n김하늘\n2\n3\n최솔\n4\n한별\n";
    assert_eq!(read(text).err(), Some(NoTable::Apart));
    let text = "1\n김하늘\n이바다\n3\n최솔\n4\n한별\n";
    assert_eq!(read(text).err(), Some(NoTable::Apart));
}

#[test]
fn a_cell_missing_anywhere_puts_no_number_to_another_name() {
    for columns in 2..=4_usize {
        for pupils in 2..=NAMES.len() {
            for with_head in [false, true] {
                let mut cells: Vec<String> = Vec::new();
                if with_head {
                    let head = ["번호", "이름", "성별", "비고"];
                    cells.extend(head[..columns].iter().map(|word| (*word).to_owned()));
                }
                let heads = cells.len();
                for (at, name) in NAMES.iter().take(pupils).enumerate() {
                    let sex = if at % 3 == 0 { "여" } else { "남" };
                    let row = [
                        (at + 1).to_string(),
                        (*name).to_owned(),
                        sex.to_owned(),
                        "전입".to_owned(),
                    ];
                    cells.extend_from_slice(&row[..columns]);
                }
                for missing in heads..cells.len() {
                    let mut less = cells.clone();
                    less.remove(missing);
                    let Ok(table) = read(&less.join("\n")) else {
                        continue;
                    };
                    let got = table.drafts();
                    for (number, name) in pairs(&got) {
                        let right = NAMES[usize::from(number.expect("a number")) - 1];
                        assert_eq!(name, right, "{columns} {pupils} {with_head} {missing}");
                    }
                    assert!(
                        pairs(&got).len() + 1 >= pupils,
                        "{columns} {pupils} {with_head} {missing}: pupils are gone"
                    );
                }
            }
        }
    }
}

#[test]
fn a_page_number_among_names_is_passed_over() {
    let got = drafts("김하늘\n이바다\n최솔\n한별\n김민수\n1\n박가람\n정다운\n");
    assert_eq!(pairs(&got).len(), 7);
    assert!(got.numbers_made);
}

#[test]
fn groups_with_a_word_before_them_are_lists_of_pupils() {
    for text in [
        "1모둠: 김하늘, 이바다, 최솔\n2모둠: 한별, 김민수\n",
        "1모둠: 김하늘 이바다 최솔\n2모둠: 한별 김민수\n",
        "가람: 김하늘/이바다/최솔\n누리: 한별/김민수\n",
    ] {
        let got = drafts(text);
        let names: Vec<_> = pairs(&got).iter().map(|(_, name)| *name).collect();
        assert_eq!(
            names,
            ["김하늘", "이바다", "최솔", "한별", "김민수"],
            "{text}"
        );
        assert!(got.numbers_made);
    }
}

#[test]
fn a_class_before_a_line_of_names_is_a_class_of_its_own() {
    for text in [
        "3학년 1반: 김하늘, 이바다, 최솔\n3학년 2반: 한별, 김민수\n",
        "3-1: 김하늘/이바다/최솔\n3-2: 한별/김민수\n",
        "3학년 1반: 1 김하늘, 2 이바다, 3 최솔\n3학년 2반: 1 한별, 2 김민수\n",
        "3학년 1반: 김하늘(1), 이바다(2), 최솔(3)\n3학년 2반: 한별(1), 김민수(2)\n",
        "3학년\n1반: 김하늘 이바다 최솔\n2반: 한별 김민수\n",
    ] {
        let table = table(text);
        let titles = table.rows.iter();
        let titles = titles.filter(|row| row.skipped == Some(Skipped::Title));
        assert!(titles.count() >= 2, "{text}");
        let got = table.drafts();
        let classes: Vec<_> = got
            .classes
            .iter()
            .map(|class| (class.name.as_str(), class.grade, class.room))
            .collect();
        assert_eq!(
            classes,
            [
                ("3학년 1반", Some(3), Some(1)),
                ("3학년 2반", Some(3), Some(2))
            ],
            "{text}"
        );
        assert_eq!(
            pairs(&got),
            [
                (Some(1), "김하늘"),
                (Some(2), "이바다"),
                (Some(3), "최솔"),
                (Some(1), "한별"),
                (Some(2), "김민수")
            ],
            "{text}"
        );
        assert_eq!(got.twice, [], "{text}");
    }
    let got = drafts("햇살반: 김하늘, 이바다\n달님반: 최솔, 한별\n");
    let names: Vec<_> = got.classes.iter().map(|class| &class.name).collect();
    assert_eq!(names, ["햇살반", "달님반"]);
}

#[test]
fn a_title_in_brackets_tells_the_class() {
    let text = "[3학년 2반 명단]\n1 김하늘\n2 이바다\n\n이상입니다. 확인 부탁드려요!";
    let got = drafts(text);
    assert_eq!(got.classes[0].name, "3학년 2반");
    assert_eq!(pairs(&got).len(), 2);
}

#[test]
fn a_family_name_in_its_own_column_is_part_of_the_name() {
    let text = "번호\t성\t이름\n1\t김\t하늘\n2\t남궁\t바다\n3\t최\t솔\n";
    assert_eq!(
        numbered(text),
        of(&[(1, "김하늘"), (2, "남궁바다"), (3, "최솔")])
    );
    // Family names that are words of a sum elsewhere.
    let text =
        "번호\t성\t이름\n1\t김\t하늘\n2\t남\t바다\n3\t남\t솔\n4\t여\t하람\n5\t명\t가람\n\t계\t5\n";
    assert_eq!(
        numbered(text),
        of(&[
            (1, "김하늘"),
            (2, "남바다"),
            (3, "남솔"),
            (4, "여하람"),
            (5, "명가람")
        ])
    );
    assert_eq!(table(text).rows[6].skipped, Some(Skipped::Total));
    // The same word is short for the sex.
    let text = "번호\t성\t이름\n1\t남\t김하늘\n2\t여\t이바다\n3\t여\t최솔\n";
    assert_eq!(
        numbered(text),
        of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")])
    );
}

#[test]
fn one_known_head_among_others_is_enough() {
    let got = drafts("이름\t국어\t수학\t영어\n김하늘\t85\t90\t80\n이바다\t90\t70\t75\n");
    assert_eq!(got.classes[0].name, "");
    assert!(got.numbers_made);
    assert_eq!(pairs(&got), [(Some(1), "김하늘"), (Some(2), "이바다")]);
    // An answer that is a head elsewhere makes none.
    let got = drafts("김하늘\tyes\n이바다\tno\n최솔\tno\n");
    assert_eq!(pairs(&got).len(), 3);
}

#[test]
fn marks_behind_the_names_are_no_numbers() {
    let got = drafts("김하늘\t85\t90\n이바다\t90\t70\n최솔\t100\t60\n");
    assert!(got.numbers_made);
    assert_eq!(pairs(&got)[0], (Some(1), "김하늘"));
    let got = drafts("김하늘\t51\n이바다\t52\n최솔\t54\n");
    assert_eq!(pairs(&got)[2], (Some(54), "최솔"));
}

#[test]
fn a_number_behind_the_name_is_the_number() {
    for text in [
        "김하늘 3번\n이바다 7번\n최솔 51번\n",
        "김하늘(3), 이바다(7), 최솔(51)",
        "김하늘(3)\n이바다 (7)\n최솔(51)\n",
    ] {
        assert_eq!(
            numbered(text),
            of(&[(3, "김하늘"), (7, "이바다"), (51, "최솔")]),
            "{text}"
        );
    }
    // Of a few it tells two of one name apart.
    let got = drafts("김하늘(1)\n김하늘(2)\n이바다\n최솔\n한별\n");
    assert!(got.numbers_made);
    assert_eq!(pairs(&got).len(), 5);
    // The number in the column of numbers is the one that counts.
    let text = "1\t김하늘(3)\n2\t이바다(7)\n3\t최솔(9)\n";
    assert_eq!(numbered(text)[1], (2, "이바다".to_owned()));
}

#[test]
fn names_side_by_side_are_all_pupils() {
    for text in [
        "김하늘\t이바다\t최솔\n한별\t김민수\t박가람\n정다운\t\t남궁솔\n",
        "1모둠\t김하늘\t이바다\t최솔\n2모둠\t한별\t김민수\t박가람\n3모둠\t정다운\t\t남궁솔\n",
    ] {
        let got = drafts(text);
        let names: Vec<_> = pairs(&got).iter().map(|(_, name)| *name).collect();
        let all = [
            "김하늘",
            "이바다",
            "최솔",
            "한별",
            "김민수",
            "박가람",
            "정다운",
            "남궁솔",
        ];
        assert_eq!(names, all, "{text}");
        assert!(got.numbers_made);
    }
    // A class in each column is read down.
    for text in [
        "1반\t2반\n김하늘\t이바다\n최솔\t한별\n\t김민수\n",
        "3학년 명단\t\n1반\t2반\n김하늘\t이바다\n최솔\t한별\n\t김민수\n",
    ] {
        let got = drafts(text);
        let classes: Vec<_> = got.classes.iter().map(|class| class.room).collect();
        assert_eq!(classes, [Some(1), Some(2)], "{text}");
        let all = [
            (Some(1), "김하늘"),
            (Some(2), "최솔"),
            (Some(1), "이바다"),
            (Some(2), "한별"),
            (Some(3), "김민수"),
        ];
        assert_eq!(pairs(&got), all, "{text}");
    }
    let got = drafts("햇살반\t\t달님반\t\n김하늘\t이바다\t최솔\t한별\n김민수\t박가람\t정다운\t\n");
    let classes: Vec<_> = got
        .classes
        .iter()
        .map(|class| (class.name.as_str(), class.pupils.len()))
        .collect();
    assert_eq!(classes, [("햇살반", 4), ("달님반", 3)]);
    // The second of two columns may be of parents.
    let got = drafts("김하늘\t김어른\n이바다\t이어른\n최솔\t최어른\n");
    assert_eq!(pairs(&got).len(), 3);
}

#[test]
fn several_tables_with_a_cell_a_line_are_read() {
    let text = "3학년 1반\n번호\n이름\n1\n김하늘\n2\n이바다\n계\n2\n\
                3학년 2반\n번호\n이름\n1\n최솔\n2\n한별\n계\n2\n";
    let got = drafts(text);
    let names: Vec<_> = got
        .classes
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    assert_eq!(names, ["3학년 1반", "3학년 2반"]);
    let second = &got.classes[1].pupils;
    let pairs: Vec<_> = second
        .iter()
        .map(|pupil| (pupil.number, pupil.name.as_str()))
        .collect();
    assert_eq!(pairs, [(Some(1), "최솔"), (Some(2), "한별")]);
    // A cell that is missing in the second one.
    let text = text.replace("최솔\n", "");
    assert_eq!(read(&text).err(), Some(NoTable::Apart));
}

#[test]
fn what_is_around_cells_a_line_is_no_pupil() {
    let text = "3학년 2반 명렬표\n(담임 정다운)\n번호\n성명\n1\n김하늘\n2\n이바다\n이상 2명\n";
    let got = drafts(text);
    assert_eq!(got.classes[0].name, "3학년 2반");
    assert_eq!(pairs(&got), [(Some(1), "김하늘"), (Some(2), "이바다")]);
    // Two blocks, the last row of them half empty.
    let text = "번호\n이름\n번호\n이름\n1\n김하늘\n3\n최솔\n2\n이바다\n\n\n";
    assert_eq!(
        numbered(text),
        of(&[(1, "김하늘"), (2, "이바다"), (3, "최솔")])
    );
}

#[test]
fn a_title_of_known_words_is_no_row_of_heads() {
    // It would make the names of the parents those of the pupils.
    let text = "학부모 연락처\n1 김하늘 김어른 010-0000-1234\n2 이바다 이어른 010-0000-1235\n";
    assert_eq!(numbered(text), of(&[(1, "김하늘"), (2, "이바다")]));
}

#[test]
fn a_class_of_names_in_other_letters_is_read() {
    let text = "1\tHaneul Smith\n2\tBada O'Neil\n3\tSol Jean-Luc\n";
    assert_eq!(
        numbered(text),
        of(&[(1, "Haneul Smith"), (2, "Bada O'Neil"), (3, "Sol Jean-Luc")])
    );
    let got = drafts("Haneul Smith\nBada O'Neil\nSol Jean-Luc\n");
    assert_eq!(pairs(&got)[2], (Some(3), "Sol Jean-Luc"));
}

#[test]
fn classes_with_a_word_for_a_name_are_told_apart() {
    let got = drafts("햇살반\n김하늘\n이바다\n\n달님반\n최솔\n이반\n한별\n");
    let classes: Vec<_> = got
        .classes
        .iter()
        .map(|class| (class.name.as_str(), class.pupils.len()))
        .collect();
    assert_eq!(classes, [("햇살반", 2), ("달님반", 3)]);
}

#[test]
fn the_same_class_of_two_years_is_two() {
    let text = "2026학년도 3학년 2반\n1 김하늘\n2 이바다\n2027학년도 3학년 2반\n1 최솔\n2 한별\n";
    let got = drafts(text);
    let names: Vec<_> = got
        .classes
        .iter()
        .map(|class| class.name.as_str())
        .collect();
    assert_eq!(names, ["2026 3학년 2반", "2027 3학년 2반"]);
    assert_eq!(got.twice, []);
}

#[test]
fn names_from_abroad_are_whole() {
    let text =
        "번호\t이름\n1\t하늘 존 스미스\n2\t응우옌 티 바다\n\tHaneul Smith\n\t솔 왕 리\n4\t김하늘\n";
    let got = drafts(text);
    assert_eq!(
        pairs(&got),
        [
            (Some(1), "하늘 존 스미스"),
            (Some(2), "응우옌 티 바다"),
            (None, "Haneul Smith"),
            (None, "솔왕리"),
            (Some(4), "김하늘")
        ]
    );
    let text = "번호\n이름\n1\n하늘 존 스미스\n2\n응우옌 티 바다\n3\n김하늘\n";
    assert_eq!(numbered(text)[1], (2, "응우옌 티 바다".to_owned()));
    let text = "번호 이름 성별 비고\n1 김하늘 남\n2 이바다 여 전출\n3 하늘 존 스미스 남\n";
    let got = drafts(text);
    assert_eq!(pairs(&got)[2], (Some(3), "하늘 존 스미스"));
    let notes: Vec<_> = got.classes[0]
        .pupils
        .iter()
        .map(|pupil| pupil.note.as_str())
        .collect();
    assert_eq!(notes, ["", "전출", ""]);
    // In two ways of writing.
    let got = drafts("1\t김하늘/KIM HANEUL\n2\t이바다/LEE BADA\n");
    assert_eq!(pairs(&got)[0], (Some(1), "김하늘"));
}

#[test]
fn more_pupils_than_a_class_has_numbers_are_kept() {
    let mut text = String::from("번호\t이름\n");
    for at in 0..130_u16 {
        writeln!(text, "{}\t{}", at + 1, syllables(at)).expect("a line");
    }
    let got = drafts(&text);
    assert_eq!(got.classes[0].pupils.len(), 130);
    assert_eq!(got.classes[0].pupils[129].number, Some(130));
}

/// A name for number `at` that no other number has.
fn syllables(at: u16) -> String {
    let syllable = |of: u32| char::from_u32(0xAC00 + of % 11_172).expect("a syllable");
    let at = u32::from(at);
    [
        syllable(588 + at * 28),
        syllable(at * 7 + 2_000),
        syllable(at * 31 + 400),
    ]
    .iter()
    .collect()
}

#[test]
fn cells_of_a_file_are_read_like_a_paste() {
    let cells = |rows: &[&[&str]]| -> Vec<Vec<String>> {
        let rows = rows.iter();
        rows.map(|row| row.iter().map(|cell| (*cell).to_owned()).collect())
            .collect()
    };
    let table = read_cells(cells(&[
        &["\u{feff}번호", "이름", "연락처"],
        &["1.0", "김하늘", "1000001234"],
        &["2.0", "이바다"],
        &[],
        &["", "", ""],
    ]))
    .expect("a table");
    assert_eq!(table.roles, [Role::Number, Role::Name, Role::Private]);
    // Each row has a cell for each column.
    assert!(table.rows.iter().all(|row| row.cells.len() == 3));
    assert_eq!(
        pairs(&table.drafts()),
        [(Some(1), "김하늘"), (Some(2), "이바다")]
    );
}

/// Parts that a paste is made of, and some that none should have.
fn part() -> impl Strategy<Value = String> {
    let words = prop::sample::select(vec![
        "\t",
        "\t",
        "\t",
        "\n",
        "\n",
        "\r\n",
        "\"",
        "\"\"",
        ",",
        " ",
        "\u{3000}",
        "\u{200b}",
        "1",
        "2",
        "15",
        "30215",
        "3-2-15",
        "1.",
        "(",
        ")",
        "번호",
        "이름",
        "학년",
        "반",
        "비고",
        "김하늘",
        "이바다",
        "남궁하늘",
        "하늘 존 스미스",
        "전출",
        "계",
        "010-0000-1234",
        "@",
        "\u{1100}",
        "\u{1161}",
        "3학년 2반",
        "담임",
        "성별",
        "남",
        "연락처",
        "-",
        "|",
        "/",
    ]);
    prop_oneof![
        9 => words.prop_map(str::to_owned),
        1 => any::<char>().prop_map(String::from),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn whatever_is_pasted_the_drafts_hold_to_their_word(parts in prop::collection::vec(part(), 0..60)) {
        let text = parts.concat();
        if let Ok(table) = read(&text) {
            let width = table.roles.len();
            prop_assert!(table.rows.iter().all(|row| row.cells.len() == width));
            let got = table.drafts();
            prop_assert!(!all_of(&got).contains("0000"));
            for class in &got.classes {
                prop_assert!(!class.pupils.is_empty());
                for pupil in &class.pupils {
                    prop_assert!(pupil.name.chars().count() >= 2);
                    prop_assert!(pupil.name.chars().count() <= paste::LONGEST);
                    prop_assert!(pupil.number.is_none_or(|number| (1..=200).contains(&number)));
                    prop_assert!(!pupil.name.contains(char::is_control));
                }
            }
        }
    }
}

/// Half a minute as a release build, for the person who changed the reading:
/// `cargo test -p rf-roster --release -- --ignored a_hundred_thousand`.
#[test]
#[ignore = "takes long; run by hand after a change of the reading"]
fn a_hundred_thousand_texts_of_any_bytes_end_well() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let whole = PRIVATE.as_bytes();
    for round in 0..100_000_u32 {
        let length = usize::try_from(next() % 400).expect("a small number");
        let mut bytes: Vec<u8> = if round % 2 == 0 {
            (0..length).map(|_| next().to_le_bytes()[0]).collect()
        } else {
            whole.to_vec()
        };
        // The other half is a list with bytes of it changed, gone or given twice.
        for _ in 0..next() % 12 {
            if bytes.is_empty() {
                break;
            }
            let at = usize::try_from(next()).unwrap_or(0) % bytes.len();
            match next() % 4 {
                0 => bytes[at] = next().to_le_bytes()[0],
                1 => bytes.truncate(at),
                2 => bytes[at] = b"\t\n\"\r ,1"[usize::try_from(next() % 7).expect("small")],
                _ => bytes.extend_from_within(at..),
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        if let Ok(table) = read(&text) {
            let _ = table.drafts();
        }
    }
}

/// How long the largest pastes take; the numbers are for a person to look at.
#[test]
#[ignore = "measures, and decides nothing"]
fn how_long_the_largest_pastes_take() {
    let measure = |name: &str, text: &str| {
        let start = std::time::Instant::now();
        let told = read(text).map(|table| table.drafts().classes.len());
        println!(
            "{name}, {} bytes: {:?} {told:?}",
            text.len(),
            start.elapsed()
        );
    };
    let row = |at: u16| {
        let (room, number, name) = (at / 30 % 40 + 1, at % 30 + 1, syllables(at));
        format!("3\t{room}\t{number}\t{name}\t남\t010-0000-1234\t가나시 다라로 12\t\n")
    };
    let cells = |at: u16| format!("{}\n{}\n남\n", at % 30 + 1, syllables(at));
    for rows in [30, 300, 3_000, 6_000, 12_000] {
        measure("a table", &(0..rows).map(row).collect::<String>());
        measure("a cell a line", &(0..rows).map(cells).collect::<String>());
    }
    for part in PARTS {
        for size in [1 << 18, 1 << 19, 1 << 20] {
            measure(&format!("{part:?}"), &part.repeat(size / part.len()));
        }
    }
}
