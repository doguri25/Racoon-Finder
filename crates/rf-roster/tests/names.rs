//! The names of the lists in texts: which of them are names, and which are parts of other words. All names
//! are invented.

use rf_roster::Roster;
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::personal::{Day, Finder, Kind, Layout};

fn finder() -> Finder {
    let names = [
        "한별",
        "이바다",
        "최솔",
        "남궁하늘",
        "김민수",
        "이수",
        "정의",
        "이사랑",
        "Ann Lee",
    ];
    let mut pupils: Vec<(u16, &str)> = (1..).zip(names).collect();
    pupils.push((15, "김하늘"));
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        number: Some(*number),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    let mut roster = Roster::default();
    let class = Draft {
        name: "3-2".to_owned(),
        grade: Some(3),
        room: Some(2),
        pupils: pupils.collect(),
    };
    roster.add(class).expect("room for a class");
    let day = |year, month, day| Day { year, month, day };
    Finder::new(&roster, day(2100, 1, 1), day(2020, 10, 1))
}

/// What was found, a line each: `Sure 김하늘`; what is no name with its kind: `List(3) Sure `.
fn names_in(text: &str, layout: Layout<'_>) -> Vec<String> {
    let hits = finder().find(text, layout, &|| false);
    let line = hits.iter().map(|hit| {
        let value = &text[hit.at.clone()];
        match hit.kind {
            Kind::Name(_) => format!("{:?} {value}", hit.grade),
            kind => format!("{kind:?} {:?} {value}", hit.grade),
        }
    });
    line.collect()
}

#[track_caller]
fn is(text: &str, all: &[&str]) {
    assert_eq!(names_in(text, Layout::Text), all, "in: {text}");
}

#[test]
fn a_name_with_a_particle_is_sure() {
    for text in [
        "김하늘",
        "김하늘은 왔다",
        "김하늘이는",
        "김하늘이가",
        "김하늘에게",
        "김하늘에게는",
        "김하늘한테도",
        "김하늘아",
        "김하늘과",
        "김하늘이랑",
        "김하늘입니다.",
        "김하늘님께",
        "김하늘 학생",
        "김하늘학생이",
        "15번김하늘",
        "15김하늘",
        "3학년 2반김하늘",
        "학생김하늘",
        "이름김하늘",
        "(김하늘)",
        "\"김하늘\"",
        "제출_김하늘.hwp",
        "김하늘3.hwp",
        "담당: 김하늘, 기록",
        "김하늘인 것",
        "김하늘이었는데",
        "김하늘이지만",
        "김하늘에게까지",
        "김하늘까지가",
        "김하늘로부터",
        "김하늘이라고는",
    ] {
        is(text, &["Sure 김하늘"]);
    }
    // The forms behind a vowel.
    for text in [
        "김민수다.",
        "김민수고",
        "김민수인 것",
        "김민수였는데",
        "김민수로부터",
        "김민수학생이었다",
    ] {
        is(text, &["Sure 김민수"]);
    }
}

#[test]
fn a_name_in_parts_is_the_same_name() {
    // As a Mac writes the name of a file.
    let split = "\u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af}";
    is(&format!("15{split}.hwp"), &[&format!("Sure {split}")]);
    is(
        &format!("{split}\u{110b}\u{1173}\u{11ab} 왔다"),
        &[&format!("Sure {split}")],
    );
    is("김\u{200b}하늘은", &["Sure 김\u{200b}하늘"]);
    // A lone final behind it does not make another syllable of its last one.
    is("이바다\u{200b}\u{11ab}", &["Sure 이바다"]);
    // A miss would say that nothing is there, so one line end is no end of it.
    is("오늘은 김하\n늘이 왔다", &["Sure 김하\n늘"]);
}

#[test]
fn a_name_in_another_word_asks() {
    for text in ["박김하늘", "김하늘누리과제", "김하늘색", "대한김하늘은"] {
        is(text, &["Ask 김하늘"]);
    }
    is("어린이사랑반", &["Ask 이사랑"]);
    is("이수증", &["Ask 이수"]);
    is("남궁하늘", &["Sure 남궁하늘"]);
}

#[test]
fn a_short_name_needs_a_second_sign() {
    for (text, name) in [
        ("정의와 진리", "정의"),
        ("과정 이수", "이수"),
        ("이수를 마친", "이수"),
        ("한별이는 왔다", "한별"),
        ("그것이 정의다", "정의"),
        // Another number than the one of the pupil.
        ("5번 정의", "정의"),
    ] {
        is(text, &[&format!("Ask {name}")]);
    }
    for (text, name) in [
        ("7번 정의", "정의"),
        ("정의(7번)", "정의"),
        ("정의 학생", "정의"),
        ("정의학생이", "정의"),
        ("이름: 정의", "정의"),
        ("성명 이수", "이수"),
        ("축구\t이수", "이수"),
        ("3학년 2반 6번 이수", "이수"),
    ] {
        is(text, &[&format!("Sure {name}")]);
    }
    is("이바다와 이수가 왔다", &["Sure 이바다", "Sure 이수"]);
    is(
        "이수와 한별, 정의",
        &["List(3) Sure ", "Sure 이수", "Sure 한별", "Sure 정의"],
    );
    // Somebody in another line says nothing.
    is("이바다가 왔다\n과정 이수", &["Sure 이바다", "Ask 이수"]);
    // Nor does a part of a word become a name in such a line.
    is("이바다가 이수증을", &["Sure 이바다", "Ask 이수"]);
}

#[test]
fn a_given_name_alone_is_none() {
    for text in ["하늘이 맑다", "하늘아", "바다의 날", "민수는", "솔이가"] {
        is(text, &[]);
    }
}

#[test]
fn a_latin_name_is_a_word_of_its_own() {
    is("Ann Lee", &["Sure Ann Lee"]);
    is("ANN LEE는", &["Sure ANN LEE"]);
    is("AnnLee.hwp", &["Sure AnnLee"]);
    is("Joann Lee", &[]);
    is("Ann Leeds", &[]);
}

#[test]
fn three_names_are_a_list() {
    is("김하늘, 이바다", &["Sure 김하늘", "Sure 이바다"]);
    is(
        "김하늘, 이바다, 김하늘",
        &["Sure 김하늘", "Sure 이바다", "Sure 김하늘"],
    );
    is(
        "김하늘\n이바다\n김민수",
        &["List(3) Sure ", "Sure 김하늘", "Sure 이바다", "Sure 김민수"],
    );
}

#[test]
fn a_sensitive_word_counts_only_near_a_name() {
    is("알레르기가 있는 학생은 보건실로", &[]);
    is(
        "김하늘: 땅콩 알레르기",
        &["Sure 김하늘", "Sensitive Ask 알레르기"],
    );
    is(
        "이바다는 ADHD 진단",
        &["Sure 이바다", "Sensitive Ask ADHD", "Sensitive Ask 진단"],
    );
    is("이바다\t축구\t천식", &["Sure 이바다", "Sensitive Ask 천식"]);
    // Fifty letters in another line, and no more.
    let near = format!("김하늘\n{}천식", "가".repeat(40));
    is(&near, &["Sure 김하늘", "Sensitive Ask 천식"]);
    let far = format!("김하늘\n{}천식", "가".repeat(60));
    is(&far, &["Sure 김하늘"]);
    let same = format!("김하늘 {} 천식", "가".repeat(60));
    is(&same, &["Sure 김하늘", "Sensitive Ask 천식"]);
    // A name that is a part of another word is no pupil.
    is("정의로운 사람의 성적", &["Ask 정의"]);
    // Parts of other words are none.
    is("김하늘의 정성적 평가", &["Sure 김하늘"]);
    let text = "천식과 정성적 평가, 성적";
    let words = finder().sensitive(text);
    let words: Vec<&str> = words.into_iter().map(|at| &text[at]).collect();
    assert_eq!(words, ["천식", "성적"]);
}

#[test]
fn a_spaced_name_counts_as_a_cell_of_its_own() {
    is(
        "번호\t이름\n15\t김 하늘\n3\t최   솔",
        &["Sure 김 하늘", "Sure 최   솔"],
    );
    is("김 하 늘", &["Sure 김 하 늘"]);
    is("15번 김 하늘", &["Sure 김 하늘"]);
    is("성명: 김　하늘 (인)", &["Sure 김　하늘"]);
    // In a sentence it is hidden and not told: `이 수` is everywhere.
    is("오늘 김 하늘이 맑다", &[]);
    is("학급의 이 수를", &[]);
}

#[test]
fn a_sheet_keeps_its_cells_apart() {
    let text = "김\t하늘\n이바다\t축구";
    assert_eq!(
        names_in(text, Layout::Cells { heads: &[text] }),
        ["Sure 이바다"]
    );
}

#[test]
fn a_list_without_names_finds_none() {
    let day = |year, month, day| Day { year, month, day };
    let finder = Finder::new(&Roster::default(), day(2100, 1, 1), day(2020, 10, 1));
    let hits = finder.find("김하늘 천식", Layout::Text, &|| false);
    assert_eq!(hits.len(), 0);
    assert_eq!(finder.to_hide("김하늘").len(), 0);
    assert_eq!(
        finder.find("010-0000-1234", Layout::Text, &|| false).len(),
        1
    );
}
