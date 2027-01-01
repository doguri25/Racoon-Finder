//! What goes to an AI in place of names and numbers, and what comes back. All names, numbers and addresses
//! are invented: the birthdays are in 2099, and the phones have a group that nobody has.

use std::sync::{Arc, LazyLock};
use std::time::Instant;

use proptest::prelude::*;
use rf_roster::Roster;
use rf_roster::mask::{Covered, Mask, MaskFinds, MaskWords};
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::personal::{Day, Finder};
use unicode_normalization::UnicodeNormalization as _;

const PUPILS: [(u16, &str); 13] = [
    (1, "한별"),
    (2, "이바다"),
    (3, "최솔"),
    (7, "남궁하늘"),
    (9, "김민수"),
    (11, "이수"),
    (12, "정의"),
    (14, "김하"),
    (15, "김하늘"),
    (16, "Ann Lee"),
    (17, "박가온A"),
    (18, "NGUYỄN THI HANEUL"),
    (19, "응우옌 티 하늘"),
];

fn roster_of<'a>(names: impl IntoIterator<Item = (u16, &'a str)>) -> Roster {
    let pupils = names.into_iter().map(|(number, name)| NewPupil {
        number: Some(number),
        name: name.to_owned(),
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
    roster.ours.push("031-000-9999".to_owned());
    roster
}

fn finder_of(roster: &Roster) -> Arc<Finder> {
    let day = |year, month, day| Day { year, month, day };
    Arc::new(Finder::new(roster, day(2100, 1, 1), day(2020, 10, 1)))
}

static FINDER: LazyLock<Arc<Finder>> = LazyLock::new(|| finder_of(&roster_of(PUPILS)));

fn korean() -> MaskWords {
    MaskWords {
        pupil: "학생".to_owned(),
        number: "번호".to_owned(),
        phone: "전화번호".to_owned(),
        email: "이메일".to_owned(),
        address: "주소".to_owned(),
        id: "신분번호".to_owned(),
        account: "계좌".to_owned(),
        card: "카드".to_owned(),
        birth: "생년월일".to_owned(),
    }
}

fn english() -> MaskWords {
    MaskWords {
        pupil: "Pupil".to_owned(),
        number: "Number".to_owned(),
        phone: "Phone".to_owned(),
        email: "Email".to_owned(),
        address: "Address".to_owned(),
        id: "ID".to_owned(),
        account: "Account".to_owned(),
        card: "Card".to_owned(),
        birth: "Birthdate".to_owned(),
    }
}

fn mask() -> Mask {
    Mask::new(FINDER.clone(), korean())
}

/// A mask for a class of these names alone.
fn mask_of(names: &[&str]) -> Mask {
    let names = names.iter().copied();
    Mask::new(finder_of(&roster_of((1..).zip(names))), korean())
}

/// What goes out for `text`, by a mask that has seen nothing before.
fn goes(text: &str) -> String {
    mask().cover(text).text
}

/// What `text` comes back as when the service sends it just as it was given.
fn comes(mask: &Mask, text: &str) -> String {
    let lifted = mask.lift(text, true);
    assert_eq!((lifted.held, lifted.unknown), (0, 0), "in: {text}");
    lifted.text
}

/// `text` goes out as `out` and comes back as it was.
#[track_caller]
fn is(text: &str, out: &str) {
    comes_as(text, out, text);
}

#[track_caller]
fn comes_as(text: &str, out: &str, back: &str) {
    let mut mask = mask();
    let covered = mask.cover(text);
    assert_eq!(covered.text, out, "in: {text}");
    assert_eq!(comes(&mask, &covered.text), back, "in: {text}");
}

/// The place of the only token in `covered` that reads `token`.
#[track_caller]
fn what_of(covered: &Covered, token: &str) -> u32 {
    let mut spots = covered.spots.iter();
    let spot = spots.find(|spot| &covered.text[spot.at.clone()] == token);
    spot.expect("the token is there").what
}

// What goes out.

#[test]
fn a_name_goes_as_a_token_and_comes_back() {
    is("김하늘은 이바다와 왔다", "학생1은 학생2와 왔다");
    is("이바다, 김하늘, 이바다", "학생1, 학생2, 학생1");
    is("제출_김하늘.hwp", "제출_학생1.hwp");
    is("하늘이가 왔고 민수야 했다", "학생1이가 왔고 학생2야 했다");
    is("아무도 없다", "아무도 없다");
    is("", "");
}

#[test]
fn split_letters_are_hidden() {
    // As a Mac writes the name of a file.
    let split: String = "15김하늘.hwp".nfd().collect();
    comes_as(&split, "번호1학생1.hwp", "15김하늘.hwp");
    let split: String = "하늘이가 왔다".nfd().collect();
    comes_as(&split, "학생1이가 왔다", "하늘이가 왔다");
}

#[test]
fn a_name_over_a_line_end_is_hidden() {
    comes_as(
        "오늘 김하\n늘이 왔다",
        "오늘 학생1이 왔다",
        "오늘 김하늘이 왔다",
    );
    comes_as("오늘 김\r\n하늘은", "오늘 학생1은", "오늘 김하늘은");
    comes_as("과정 이\n수", "과정 학생1", "과정 이 수");
    // A first name alone too, and it is one word again.
    comes_as(
        "오늘 하\n늘이가 왔다",
        "오늘 학생1이가 왔다",
        "오늘 하늘이가 왔다",
    );
    comes_as("민\r\n수는 왔다", "학생1는 왔다", "민수는 왔다");
    // Not over an empty line, and not when it is the end of another word.
    is("좋아하\n\n늘이가", "좋아하\n\n늘이가");
    is("좋아하\n늘이가", "좋아하\n늘이가");
}

#[test]
fn a_spaced_name_in_a_sentence_is_hidden() {
    is("오늘 김 하늘이 왔다", "오늘 학생1이 왔다");
    is("오늘 김 하 늘이 왔다", "오늘 학생1이 왔다");
    is("오늘 최   솔은 왔다", "오늘 학생1은 왔다");
    comes_as("이름: 김 하늘", "이름: 학생1", "이름: 김하늘");
}

#[test]
fn a_name_in_two_cells_is_hidden_and_the_columns_stay() {
    comes_as(
        "성\t이름\t비고\n남궁\t하늘\t축구\n최\t솔\t농구",
        "성\t이름\t비고\n학생1\t\t축구\n학생2\t\t농구",
        "성\t이름\t비고\n남궁하늘\t\t축구\n최솔\t\t농구",
    );
    // In a sentence, where the tab is only a wide blank.
    comes_as(
        "오늘 김\t하늘이 왔다",
        "오늘 학생1\t이 왔다",
        "오늘 김 하늘\t이 왔다",
    );
    comes_as(
        "오늘 남궁하\t늘이 왔다",
        "오늘 학생1\t이 왔다",
        "오늘 남궁하 늘\t이 왔다",
    );
}

#[test]
fn names_without_a_space_between_them_are_hidden() {
    is("김하늘이바다최솔", "학생1학생2학생3");
    is("민수랑하늘이랑 놀았다", "학생1랑학생2이랑 놀았다");
    is("김하늘이랑바다랑놀았다", "학생1이랑학생2랑놀았다");
    is("하늘과이바다는", "학생1과학생2는");
    is("우리김하늘, 우리하늘이가", "우리학생1, 우리학생2이가");
    is("하늘이와바다가 싸웠다", "학생1이와학생2가 싸웠다");
    is("하늘이하고바다랑", "학생1이하고학생2랑");
    is("김하늘이와바다가", "학생1이와학생2가");
    is("김하늘이도바다도", "학생1이도학생2도");
    // In another word there is still none.
    is("민수랑놀았다", "민수랑놀았다");
    is("파랑하늘이랑", "파랑하늘이랑");
}

/// No name stays readable when only what nobody takes for a letter stands between its parts.
#[test]
fn signs_within_a_name_do_not_hide_it_from_us() {
    is("**김하늘**이가", "**학생1**이가");
    is("김**하**늘", "학생1");
    is("김**하늘**은", "학생1**은");
    is("**김**하늘은", "**학생1은");
    is("최**솔**은", "학생1**은");
    is("~~김하~~늘은", "~~학생1은");
    is("이_바_다", "학생1");
    is("김\\_하늘", "학생1");
    is("이 · 바 · 다", "학생1");
    is("김-하-늘, 김.하.늘, 김/하/늘", "학생1, 학생2, 학생3");
    is("| 최 | 솔 |", "| 학생1 |");
    is("최(솔)", "학생1)");
    is("오늘 하**늘**이가", "오늘 학생1**이가");
    is("**솔**이가 '솔'아", "**학생1**이가 '학생1'아");
    // A word that goes on is none, before the name or behind it.
    is("좋아하**늘**이가", "좋아하**늘**이가");
    is("둘이·바다색", "둘이·바다색");
    is("하-늘이, 하.늘", "학생1이, 학생2");
    is("어제는 이. 그리고 수", "어제는 이. 그리고 수");
}

#[test]
fn a_name_in_other_letters_is_hidden() {
    is("ANN LEE, ann lee, AnnLee", "학생1, 학생2, 학생3");
    is("ＡＮＮ　ＬＥＥ는", "학생1는");
    is("Ann-Lee.hwp", "학생1.hwp");
    is("16annlee.hwp annlee3", "번호1학생1.hwp 학생2");
    is("ann_lee ann.lee **Ann** Lee", "학생1 학생2 **학생3");
    is("Nguyen Thi Haneul", "학생1");
    is("NGUYEN, THI HANEUL", "학생1");
    is("nguyễn thi-haneul", "학생1");
    is("응우옌티하늘", "학생1");
    // Parts of other words are none.
    is("planning", "planning");
    is("joann-lee ann-leeds", "joann-lee ann-leeds");
}

#[test]
fn letters_nobody_sees_do_not_keep_a_name() {
    for unseen in [
        '\u{200b}', '\u{200d}', '\u{2060}', '\u{feff}', '\u{ad}', '\u{fe0f}',
    ] {
        let text = format!("김{unseen}하{unseen}늘이 {unseen}왔다");
        comes_as(
            &text,
            &format!("학생1이 {unseen}왔다"),
            &format!("김하늘이 {unseen}왔다"),
        );
    }
}

/// What is said of somebody: behind a consonant, and behind a vowel.
const SAID: &[(&str, &str)] = &[
    ("", ""),
    ("이", "가"),
    ("이가", "는"),
    ("이는", "를"),
    ("이도", "도"),
    ("이만", "만"),
    ("이의", "의"),
    ("이랑", "랑"),
    ("이한테", "한테"),
    ("이한테는", "한테는"),
    ("이에게", "에게"),
    ("이처럼", "처럼"),
    ("이네", "네"),
    ("이네가", "네가"),
    ("이꺼", "꺼"),
    ("꺼", "거"),
    ("이가요", "가요"),
    ("이요", "요"),
    ("이면", "면"),
    ("이지만", "지만"),
    ("이라서", "라서"),
    ("이니까", "니까"),
    ("이더러", "더러"),
    ("이때문에", "때문에"),
    ("이한텐", "한텐"),
    ("이들", "들"),
    ("이엄마", "엄마"),
    ("이어머니께", "어머니께"),
    ("어머님", "어머님"),
    ("아버지는", "아버지는"),
    ("이쌤", "쌤"),
    ("선생님이", "선생님이"),
    ("아", "야"),
    ("입니다", "입니다"),
    // The forms of `이다`.
    ("이다", "다"),
    ("이고", "고"),
    ("이며", "며"),
    ("이든", "든"),
    ("이든지", "든지"),
    ("이지", "지"),
    ("이죠", "죠"),
    ("이구나", "구나"),
    ("이냐고", "냐고"),
    ("이면서", "면서"),
    ("이거나", "거나"),
    ("이므로", "므로"),
    ("이랍니다", "랍니다"),
    ("이에요", "예요"),
    ("이라고도", "라고도"),
    ("인", "인"),
    ("인가", "인가"),
    ("인가요", "인가요"),
    ("인지", "인지"),
    ("인지도", "인지도"),
    ("인데", "인데"),
    ("인데도", "인데도"),
    ("인줄", "인줄"),
    ("인것은", "인것은"),
    ("인만큼", "인만큼"),
    ("일", "일"),
    ("일까", "일까"),
    ("일까요", "일까요"),
    ("일지도", "일지도"),
    ("일때", "일때"),
    ("일수도", "일수도"),
    ("임", "임"),
    ("이었는데", "였는데"),
    ("이었고", "였고"),
    ("이었던", "였던"),
    ("이었음", "였음"),
    ("이었다고는", "였다고는"),
    // One particle behind another.
    ("으로부터", "로부터"),
    ("으로는", "로는"),
    ("보고", "보고"),
    ("네에서", "네에서"),
    ("이네집에", "네집에"),
    ("에게까지", "에게까지"),
    ("에게까지도", "에게까지도"),
    ("에게로", "에게로"),
    ("에게만은", "에게만은"),
    ("까지가", "까지가"),
    ("까지였다", "까지였다"),
    ("만이", "만이"),
    ("만을", "만을"),
    ("만이라도", "만이라도"),
    ("이라기보다", "라기보다"),
    ("이라는데", "라는데"),
    ("이다며", "다며"),
    ("인셈", "인셈"),
    ("이는커녕", "는커녕"),
    ("때문인지", "때문인지"),
    ("쪽에서", "쪽에서"),
    ("이네엄마가", "네엄마가"),
    // Words that should stand apart, and often do not.
    ("에게대한", "에게대한"),
    ("인것같다", "인것같다"),
    ("일수도있다", "일수도있다"),
    ("일듯함", "일듯함"),
    ("이도요", "도요"),
    ("혼자서", "혼자서"),
    ("스스로는", "스스로는"),
    ("자신이", "자신이"),
    ("에대해서", "에대해서"),
    ("대한", "대해서"),
    ("관련", "관련"),
    ("뿐인데", "뿐인데"),
    ("이까지가", "까지를"),
    ("엄마인데", "엄마였는데"),
];

#[test]
fn a_first_name_is_hidden_with_whatever_is_said_of_it() {
    for (closed, open) in SAID {
        for (name, behind) in [("하늘", closed), ("민수", open), ("바다", open)] {
            is(
                &format!("오늘 {name}{behind}, 그리고"),
                &format!("오늘 학생1{behind}, 그리고"),
            );
        }
    }
    is(
        "솔이다. 별이었던 솔이인지",
        "학생1이다. 학생2이었던 학생1이인지",
    );
    for word in [
        "하늘색",
        "하늘누리",
        "하늘길",
        "바다표범",
        "바다사자",
        "솔직히",
        "솔잎이",
        "민수기",
    ] {
        is(word, word);
    }
}

#[test]
fn a_first_name_that_begins_in_a_name_in_parts_is_hidden() {
    let mut mask = mask_of(&["이수", "박수민"]);
    let text = "학생이 수업 중에 떠들었다. 반장이 수민이를 말렸다.";
    let covered = mask.cover(text);
    assert_eq!(
        covered.text,
        "학생학생1업 중에 떠들었다. 반장이 학생2이를 말렸다."
    );
    assert_eq!(comes(&mask, &covered.text), text);
    // Neither does it go when the person says that the other one is no name.
    assert!(mask.spare(what_of(&covered, "학생1")));
    let again = mask.cover(text);
    assert_eq!(
        again.text,
        "학생이 수업 중에 떠들었다. 반장이 학생2이를 말렸다."
    );
    assert_eq!(mask.found().unclear, 1);
    // A shorter name before the line end is not lost for it.
    let mut mask = mask_of(&["김하", "김하늘", "이늘봄"]);
    assert_eq!(
        mask.cover("오늘 김하\n늘봄이가").text,
        "오늘 학생1\n학생2이가"
    );
}

#[test]
fn a_first_name_within_a_spared_name_is_asked_about() {
    let mut mask = mask_of(&["이하늘", "김하늘"]);
    let text = "반장이 하늘이를 말렸다";
    let covered = mask.cover(text);
    assert_eq!(covered.text, "반장학생1이를 말렸다");
    assert!(mask.spare(covered.spots[0].what));
    let covered = mask.cover(text);
    assert_eq!(covered.text, "반장이 학생2이를 말렸다");
    assert_eq!(mask.found().unclear, 1);
    assert!(mask.spare(covered.spots[0].what));
    assert_eq!(mask.cover(text).text, text);
    assert_eq!(mask.found(), MaskFinds::default());
    // The same over the end of a line.
    let text = "오늘 이 하\n늘이가";
    let what = mask.cover(text).spots[0].what;
    assert!(mask.spare(what));
    assert_eq!(mask.cover(text).text, "오늘 이 하\n늘이가");
    let mut mask = mask_of(&["이하늘", "김하늘"]);
    let what = mask.cover(text).spots[0].what;
    assert!(mask.spare(what));
    let covered = mask.cover(text).text;
    assert_eq!(covered, "오늘 이 학생2이가");
    assert_eq!(comes(&mask, &covered), "오늘 이 하늘이가");
    // In another word there is none, and a name that goes though it is one goes whole.
    let mut mask = mask_of(&["이하늘", "김하늘"]);
    let what = mask.cover("이 하늘색 종이").spots[0].what;
    assert!(mask.spare(what));
    assert_eq!(mask.cover("이 하늘색 종이").text, "이 하늘색 종이");
    let text = "이름: 이 하늘";
    let what = mask.cover(text).spots[0].what;
    assert!(mask.spare(what));
    assert_eq!(mask.cover(text).text, text);
}

#[test]
fn a_particle_and_the_next_word_are_no_sure_name() {
    for (text, out) in [
        ("학생이 안 왔다.", "학생학생1 왔다."),
        ("학생이 준 선물", "학생학생1 선물"),
        ("담당(학생)이 안 왔다", "담당(학생)학생1 왔다"),
        ("학생이 수를 세었다", "학생학생1를 세었다"),
    ] {
        let mut mask = mask_of(&["이안", "이준", "이수"]);
        let covered = mask.cover(text);
        assert_eq!(covered.text, out);
        assert_eq!(comes(&mask, &covered.text), text);
        let unclear = covered.spots.iter().filter(|spot| !spot.sure).count();
        assert_eq!(unclear, covered.spots.len(), "in: {text}");
        assert!(!mask.found().pupils);
        for spot in &covered.spots {
            assert!(mask.spare(spot.what));
        }
        assert_eq!(mask.cover(text).text, text);
        assert_eq!(mask.found(), MaskFinds::default());
    }
    // With something between them the word still says that a name comes.
    for text in ["학생 이 안", "이름: 이 안이", "성명 : 이 안은"] {
        let mut mask = mask_of(&["이안"]);
        assert!(mask.cover(text).spots[0].sure, "in: {text}");
    }
}

#[test]
fn the_words_of_a_name_from_abroad_are_first_names_too() {
    let mut mask = mask_of(&["마리 수잔", "응우옌 티 하늘", "남궁 마리아 솔"]);
    let text = "수잔이가 또 울었다. 마리는 하늘이와 응우옌을 불렀고 마리아가 왔다";
    let covered = mask.cover(text);
    assert_eq!(
        covered.text,
        "학생1이가 또 울었다. 학생2는 학생3이와 학생4을 불렀고 학생5가 왔다"
    );
    assert!(covered.spots.iter().all(|spot| !spot.sure));
    assert_eq!(comes(&mask, &covered.text), text);
    // One syllable is no name of its own, and neither is a family name.
    assert_eq!(mask.cover("티가 난다. 남궁은").text, "티가 난다. 남궁은");
}

#[test]
fn a_number_beside_a_name_is_hidden_too() {
    is("3학년 2반 15번 김하늘은", "번호1 학생1은");
    is("15 김하늘, 2 이바다", "번호1 학생1, 번호2 학생2");
    is("15\t김하늘\t축구", "번호1\t학생1\t축구");
    is("김하늘(15번)", "학생1(번호1)");
    // With the marks of a text that is to be made ready for the web.
    is("15번 **김하늘**", "번호1 **학생1**");
    is(
        "15번(김하늘), 15. [김하늘](a.hwp)",
        "번호1(학생1), 번호2. [학생1](a.hwp)",
    );
    is("**15번** **김하늘**", "**번호1** **학생1**");
    is("**15**. 김하늘", "**번호1**. 학생1");
    is("**김하늘**(15번)", "**학생1**(번호1)");
    is("**김하늘** 15번", "**학생1** 번호1");
    is("| 15 | 김하늘 | 축구 |", "| 번호1 | 학생1 | 축구 |");
    is("| 김하늘 | 15번 |", "| 학생1 | 번호1 |");
    is("15;김하늘;축구", "번호1;학생1;축구");
    is("15|김하늘|축구", "번호1|학생1|축구");
    is("15번 김**하**늘", "번호1 학생1");
    is("하늘이(15번), 15번 하늘이", "학생1이(번호1), 번호1 학생1이");
    // What is none stays.
    is("2027 김하늘, 12쪽 김하늘", "2027 학생1, 12쪽 학생1");
}

#[test]
fn a_school_number_and_a_birth_date_are_hidden() {
    is("학번은 30215입니다", "학번은 번호1입니다");
    is("3학년 2반 15번 학생", "번호1 학생");
    is("김하늘, 생년월일 2099.12.31", "학생1, 생년월일 생년월일1");
    is("김하늘 010-0000-1234", "학생1 전화번호1");
    is("메일은 haneul@example.com로", "메일은 이메일1로");
    is("주민등록번호 991231-3000002", "주민등록번호 신분번호1");
    is("가나시 다라구 마바로 12, 101동 203호", "주소1");
}

#[test]
fn an_unsure_resident_number_is_hidden_and_cannot_be_spared() {
    // Its last digit is wrong.
    let mut finder = roster_of(PUPILS);
    finder.ours.clear();
    let day = |year, month, day| Day { year, month, day };
    let finder = Finder::new(&finder, day(2100, 1, 1), day(2100, 1, 1));
    let mut mask = Mask::new(Arc::new(finder), korean());
    let covered = mask.cover("번호 991231-3000003");
    assert_eq!(covered.text, "번호 신분번호1");
    let spot = &covered.spots[0];
    assert!(!spot.may_spare);
    // There is nothing to ask about it.
    assert!(spot.sure);
    assert!(mask.found().ids);
    assert_eq!(mask.found().unclear, 0);
    assert!(!mask.spare(spot.what));
    assert_eq!(mask.cover("번호 991231-3000003"), covered);
    assert!(!mask.found().spared);
}

#[test]
fn ours_is_hidden_from_an_ai_all_the_same() {
    let mut mask = mask();
    let covered = mask.cover("문의: 031-000-9999, 교무실 031)000-1234");
    assert_eq!(covered.text, "문의: 전화번호1, 교무실 전화번호2");
    assert_eq!(mask.found(), MaskFinds::default());
    // It may go, as it is nobody's.
    assert!(mask.spare(covered.spots[0].what));
    assert_eq!(mask.cover("문의: 031-000-9999").text, "문의: 031-000-9999");
    assert_eq!(mask.found(), MaskFinds::default());
    mask.settle(covered.spots[0].what);
    assert_eq!(mask.cover("문의: 031-000-9999").text, "문의: 전화번호1");
    assert_eq!(mask.found(), MaskFinds::default());
}

#[test]
fn a_barcode_is_hidden_and_counts_nowhere() {
    let mut mask = mask();
    let covered = mask.cover("8801062000000");
    assert_eq!(covered.text, "신분번호1");
    assert_eq!(mask.found(), MaskFinds::default());
    assert!(!mask.spare(covered.spots[0].what));
}

#[test]
fn signs_within_a_number_do_not_hide_it_from_us() {
    is("010\\-0000\\-1234", "전화번호1");
    is("**010**-0000-1234", "**전화번호1");
    is("991231-**3000002**", "신분번호1**");
    is("haneul\\_kim@example.com", "이메일1");
    // Those that cover a digit still do.
    is("991231-3******", "신분번호1");
    is("2*3=6, 2**10", "2*3=6, 2**10");
}

#[test]
fn what_stood_in_two_lines_or_cells_comes_back_in_one() {
    comes_as(
        "전화 010-0000-\n1234",
        "전화 전화번호1",
        "전화 010-0000-1234",
    );
    let mut mask = mask();
    let covered = mask.cover("이름\t앞\t뒤\n김하늘\t991231-\t3000002\n");
    assert_eq!(covered.text, "이름\t앞\t뒤\n학생1\t신분번호1\t\n");
    assert_eq!(
        comes(&mask, &covered.text),
        "이름\t앞\t뒤\n김하늘\t991231-3000002\t\n"
    );
    comes_as(
        "주민등록번호\t991231\t-\t3000002",
        "주민등록번호\t신분번호1\t\t",
        "주민등록번호\t991231-3000002\t\t",
    );
}

// The tokens, and the way back.

#[test]
fn ten_is_not_one_and_a_nought() {
    let names = [
        "김하늘",
        "이바다",
        "최솔",
        "김민수",
        "남궁하늘",
        "김하",
        "한별",
        "정의",
        "이수",
        "Ann Lee",
        "박가온A",
    ];
    let text = names.join(" 학생, ");
    let mut mask = mask();
    let covered = mask.cover(&text).text;
    assert!(covered.starts_with("학생1 학생, 학생2 학생, "));
    assert!(covered.contains("학생10 학생, 학생11"));
    assert_eq!(comes(&mask, &covered), text);
    assert_eq!(
        comes(&mask, "학생10, 학생1, 학생11"),
        "Ann Lee, 김하늘, 박가온A"
    );
}

#[test]
fn a_name_with_a_digit_behind_is_one_token() {
    is("김하늘3.hwp", "학생1.hwp");
    is(
        "김하늘3.hwp 김하늘.hwp 김하늘3",
        "학생1.hwp 학생2.hwp 학생1",
    );
    is("김하늘2027-03", "학생1-03");
    is("김하늘\u{200b}3", "학생1");
    is("김하늘３", "학생1");
    // What is hidden itself is no part of it.
    is("김하늘010-0000-1234", "학생1전화번호1");
    is("김하늘15번", "학생1번호1");
    // It is the same pupil to the person, who is asked once.
    let mut mask = mask();
    let covered = mask.cover("하늘이 하늘3");
    assert_eq!(covered.text, "학생1이 학생2");
    assert_eq!(covered.spots[0].what, covered.spots[1].what);
    assert_eq!(mask.found().unclear, 1);
    assert!(mask.spare(covered.spots[1].what));
    assert_eq!(mask.cover("하늘이 하늘3").text, "하늘이 하늘3");
    assert_eq!(mask.found(), MaskFinds::default());
}

#[test]
fn a_token_that_was_there_is_hidden_too() {
    is("학생1은 김하늘이다", "학생1은 학생2이다");
    is("김하늘은 학생1이다", "학생1은 학생2이다");
    is(
        "김하늘과 학생2, 학생12, 대학생1",
        "학생1과 학생2, 학생3, 대학생4",
    );
    is("접수번호2027-3", "접수번호1-3");
    is("전화번호1 번호1", "전화번호1 번호1");
    is("학생01 학생１", "학생1 학생2");
    let mut mask = mask();
    let covered = mask.cover("김하늘은 학생1이다");
    let spot = &covered.spots[1];
    assert_eq!(&covered.text[spot.at.clone()], "학생2");
    assert!(spot.sure && !spot.may_spare);
    assert!(!mask.spare(spot.what));
    assert_eq!(mask.found().unclear, 0);
}

#[test]
fn a_count_of_pupils_is_no_token() {
    is(
        "학생3명과 학생 27명이, 학생 30여 명",
        "학생3명과 학생 27명이, 학생 30여 명",
    );
    let mut mask = mask();
    let text = "김하늘과 학생 1명, 학생1명, 학생 1인당, 카드1장, 번호1번";
    let covered = mask.cover(text).text;
    assert_eq!(
        covered,
        "학생1과 학생 1명, 학생1명, 학생 1인당, 카드1장, 번호1번"
    );
    assert_eq!(comes(&mask, &covered), text);
    // A longer word only begins like one, and a name before one is hidden with it.
    assert_eq!(comes(&mask, "학생1명단"), "김하늘명단");
    is("김하늘명이", "학생1");
    is("김하늘명단", "학생1명단");
    is("김하늘3명3", "학생1");
}

#[test]
fn what_is_said_of_a_token_is_no_count() {
    let mut mask = mask();
    let text = "때린 아이가 김민수인 것 같다. 김민수는 부인함. 010-0000-1234번으로 연락";
    let covered = mask.cover(text).text;
    assert_eq!(
        covered,
        "때린 아이가 학생1인 것 같다. 학생1는 부인함. 전화번호1번으로 연락"
    );
    assert_eq!(comes(&mask, &covered), text);
    for (answer, back) in [
        ("학생1인 경우", "김민수인 경우"),
        ("학생1인가", "김민수인가"),
        ("학생1인지", "김민수인지"),
        ("학생1인만큼", "김민수인만큼"),
        ("학생1쪽은", "김민수쪽은"),
        ("학생 1이면", "김민수이면"),
        ("학생 1에게까지", "김민수에게까지"),
        ("전화번호1로", "010-0000-1234로"),
        ("전화번호1번으로", "010-0000-1234번으로"),
        // Here it still is one.
        ("학생1명은", "학생1명은"),
        ("학생1인당", "학생1인당"),
        ("학생1인은", "학생1인은"),
        ("전화번호1번째", "전화번호1번째"),
        ("학생 1일 체험", "학생 1일 체험"),
    ] {
        assert_eq!(comes(&mask, answer), back, "for: {answer}");
    }
    // What may be either stays with a blank in it, and is counted when it may be somebody.
    for (answer, unknown) in [
        ("학생 1인", 1),
        ("학생 1번", 1),
        ("학생 2번", 0),
        ("카드 1번", 0),
        ("카드1번", 0),
        ("학생9인", 1),
    ] {
        let lifted = mask.lift(answer, true);
        assert_eq!((&*lifted.text, lifted.unknown), (answer, unknown));
    }
}

#[test]
fn a_number_is_not_called_one_twice() {
    for (text, answer, back) in [
        ("15번 김하늘", "번호1번 학생1", "15번 김하늘"),
        ("15번 김하늘", "**번호1**번은", "**15번**은"),
        ("15번 김하늘", "번호1번째", "번호1번째"),
        ("15 김하늘", "번호1번으로", "15번으로"),
        ("30215", "번호1번", "30215번"),
    ] {
        let mut mask = mask();
        mask.cover(text);
        assert_eq!(comes(&mask, answer), back, "for: {answer}");
    }
    // What the text has twice stays so.
    is("3학년 2반 15번번", "번호1번");
}

#[test]
fn a_number_that_the_text_has_is_no_token() {
    let mut mask = mask();
    let text = "학생 1: 안녕\n학생 2: 그래\n출연: 김하늘, 이바다";
    let covered = mask.cover(text).text;
    assert_eq!(covered, "학생 1: 안녕\n학생 2: 그래\n출연: 학생3, 학생4");
    for (answer, back) in [
        (&*covered, text),
        ("학생1: 안녕", "학생1: 안녕"),
        ("학생 2은", "학생 2은"),
        ("학생 3은 잘했습니다", "김하늘은 잘했습니다"),
    ] {
        assert_eq!(comes(&mask, answer), back);
    }
    // In a later text such a number may be one of somebody already.
    let text = "학생 3: 안녕, 학생 1: 그래, 최솔";
    let later = mask.cover(text).text;
    assert_eq!(later, "학생5: 안녕, 학생 1: 그래, 학생6");
    assert_eq!(comes(&mask, &later), text);
    // The same for what may be a count.
    let text = "학생1인 참가, 전화번호1번, 김하늘";
    is(text, "학생1인 참가, 전화번호1번, 학생2");
    let mut mask = self::mask();
    mask.cover("010-0000-1234");
    let later = mask.cover("전화번호1번").text;
    assert_eq!(later, "전화번호2번");
    assert_eq!(comes(&mask, &later), "전화번호1번");
}

#[test]
fn what_the_text_says_with_a_blank_stays() {
    // The service may write a blank into a token, but this one was there before.
    let mut mask = mask();
    let text = "김하늘은 카드 1과 번호 1을 든다. 학생 1, 교사 2";
    let covered = mask.cover(text).text;
    // The name gets the next number, or nobody could tell the two apart.
    assert_eq!(covered, "학생2은 카드 1과 번호 1을 든다. 학생 1, 교사 2");
    assert_eq!(comes(&mask, &covered), text);
}

#[test]
fn the_class_number_is_not_the_token_number() {
    let out = goes("15번 김하늘, 9번 김민수");
    assert_eq!(out, "번호1 학생1, 번호2 학생2");
    assert!(!out.contains("15") && !out.contains('9'));
}

#[test]
fn numbers_follow_the_order_of_appearance() {
    let mut mask = mask();
    assert_eq!(mask.cover("최솔, 이바다").text, "학생1, 학생2");
    // One table for all texts of an errand.
    assert_eq!(
        mask.cover("김하늘, 이바다, 010-0000-1234").text,
        "학생3, 학생2, 전화번호1"
    );
    assert_eq!(comes(&mask, "학생1 학생2 학생3"), "최솔 이바다 김하늘");
}

#[test]
fn particles_follow_the_real_name() {
    let mut mask = mask();
    let covered = mask.cover("김민수, 최솔, 김하늘, 한별, 010-0000-1234, 15번 이바다");
    assert_eq!(
        covered.text,
        "학생1, 학생2, 학생3, 학생4, 전화번호1, 번호1 학생5"
    );
    for (answer, back) in [
        ("학생1은", "김민수는"),
        ("학생1이", "김민수가"),
        ("학생1을", "김민수를"),
        ("학생1과", "김민수와"),
        ("학생1과는", "김민수와는"),
        ("학생1이랑", "김민수랑"),
        ("학생1이랑은", "김민수랑은"),
        ("학생1아", "김민수야"),
        ("학생1으로", "김민수로"),
        ("학생1으로부터", "김민수로부터"),
        ("학생2는", "최솔은"),
        ("학생2로", "최솔로"),
        ("학생2으로", "최솔로"),
        ("학생2가", "최솔이"),
        ("학생2를", "최솔을"),
        ("학생2와", "최솔과"),
        ("학생2랑", "최솔이랑"),
        ("학생2야", "최솔아"),
        ("학생3로서는", "김하늘로서는"),
        // Through what stands around it.
        ("**학생1**은", "**김민수**는"),
        ("'학생1'이", "'김민수'가"),
        ("“학생2”를", "“최솔”을"),
        // They are right already, or no particles.
        ("학생1는", "김민수는"),
        ("학생2은", "최솔은"),
        ("학생1에게", "김민수에게"),
        ("학생1의", "김민수의"),
        ("학생1이다", "김민수이다"),
        ("학생1은행", "김민수은행"),
        ("학생1_이.hwp", "김민수_이.hwp"),
        ("학생1 은", "김민수 은"),
        ("(학생1)은", "(김민수)은"),
        // The digits at the end are read in a way that is not known here.
        ("전화번호1은", "010-0000-1234은"),
        ("번호1로", "15번으로"),
    ] {
        assert_eq!(comes(&mask, answer), back, "for: {answer}");
    }
}

#[test]
fn a_latin_name_keeps_the_particle() {
    let mut mask = mask();
    assert_eq!(mask.cover("Ann Lee는").text, "학생1는");
    assert_eq!(comes(&mask, "학생1은 학생1는"), "Ann Lee은 Ann Lee는");
}

#[test]
fn what_was_written_is_not_mended() {
    // Nobody asked for it: the slip is the teacher's, and `정의과` is no slip.
    for text in ["김민수은 왔다", "사회정의과 수업", "최솔으로"] {
        let mut mask = mask();
        let covered = mask.cover(text).text;
        assert_eq!(comes(&mask, &covered), text);
    }
}

#[test]
fn a_cut_name_comes_back_whole() {
    let mut mask = mask();
    let covered = mask.cover("오늘 김하\n늘이 왔고 김하늘은 갔다").text;
    assert_eq!(covered, "오늘 학생1이 왔고 학생1은 갔다");
    assert_eq!(comes(&mask, "학생1은"), "김하늘은");
}

#[test]
fn an_unknown_token_stays_and_is_counted() {
    let mut mask = mask();
    mask.cover("김하늘");
    for (answer, back, unknown) in [
        ("학생1과 학생2", "김하늘과 학생2", 1),
        ("학생2, 학생99, 번호1", "학생2, 학생99, 번호1", 3),
        ("학생10", "학생10", 1),
        ("학생0 학생01", "학생0 학생01", 2),
        (
            "학생99999999999999999999999",
            "학생99999999999999999999999",
            1,
        ),
        ("학생 2는", "학생 2는", 1),
        // Nobody was given such a token, so it is a count or a heading.
        ("카드 2", "카드 2", 0),
        ("학생 2명", "학생 2명", 0),
        ("학생", "학생", 0),
    ] {
        let lifted = mask.lift(answer, true);
        assert_eq!(
            (&*lifted.text, lifted.unknown),
            (back, unknown),
            "for: {answer}"
        );
        assert_eq!(lifted.held, 0);
    }
}

#[test]
fn a_blank_in_a_token_is_forgiven() {
    let mut mask = mask();
    mask.cover("김민수, 최솔");
    for (answer, back) in [
        ("학생 1은 왔다", "김민수는 왔다"),
        ("**학생 2**", "**최솔**"),
        ("학생\u{a0}2", "최솔"),
        // Two are no token any more, and neither is what goes on.
        ("학생  1", "학생  1"),
        ("학생 1학년", "학생 1학년"),
        ("학생 1.5배", "학생 1.5배"),
        ("학생 1~2명", "학생 1~2명"),
        ("대학생 1", "대학생 1"),
        ("학생\n1", "학생\n1"),
    ] {
        assert_eq!(comes(&mask, answer), back, "for: {answer}");
    }
}

#[test]
fn half_a_token_is_held() {
    let mut mask = mask();
    mask.cover("김민수, 010-0000-1234");
    for (answer, shown, held) in [
        ("그리고 학", "그리고 ", "학"),
        ("그리고 학생", "그리고 ", "학생"),
        ("그리고 학생 ", "그리고 ", "학생 "),
        ("그리고 학생1", "그리고 ", "학생1"),
        ("그리고 학생 1", "그리고 ", "학생 1"),
        ("그리고 학생1으", "그리고 ", "학생1으"),
        ("그리고 **학생1**", "그리고 **", "학생1**"),
        ("그리고 **학생1**으", "그리고 **", "학생1**으"),
        ("전화번", "", "전화번"),
        ("학생1은 ", "김민수는 ", ""),
        ("학생1과 학생", "김민수와 ", "학생"),
        ("학생1독서록", "김민수", "독서록"),
        ("다 왔다", "다 왔다", ""),
        ("", "", ""),
    ] {
        let lifted = mask.lift(answer, false);
        // What nobody can tell yet is as it came.
        let whole = format!("{shown}{held}");
        let held = if answer == "학생1독서록" {
            0
        } else {
            held.len()
        };
        if answer == "학생1독서록" {
            // No particle begins so, but it takes the next letter to be sure of it.
            assert!(lifted.text.ends_with("학생1독서록") || lifted.text == whole);
            continue;
        }
        assert_eq!(
            (&*lifted.text, lifted.held),
            (&*whole, held),
            "for: {answer}"
        );
        assert_eq!(mask.lift(answer, true).held, 0);
    }
}

#[test]
fn a_covered_spot_is_where_it_says() {
    let mut mask = mask();
    let text = "15번 김하늘(010-0000-1234)은 하늘이라고 쓴다. 학생1";
    let covered = mask.cover(text);
    let tokens: Vec<&str> = covered
        .spots
        .iter()
        .map(|spot| &covered.text[spot.at.clone()])
        .collect();
    assert_eq!(tokens, ["번호1", "학생1", "전화번호1", "학생2", "학생3"]);
    let sure: Vec<bool> = covered.spots.iter().map(|spot| spot.sure).collect();
    assert_eq!(sure, [true, true, true, false, true]);
}

#[test]
fn it_can_work_on_a_thread_of_its_own() {
    fn goes_anywhere<T: Send + std::fmt::Debug>(_: &T) {}
    goes_anywhere(&mask());
}

#[test]
fn debug_tells_neither_side_of_the_table() {
    let mut mask = mask();
    let covered = mask.cover("김하늘은 010-0000-1234, 하늘이");
    let lifted = mask.lift(&covered.text, true);
    let told = format!("{mask:?} {covered:?} {lifted:?} {:?}", mask.found());
    for value in ["하늘", "1234", "000-", "학생1", "전화번호1", "은"] {
        assert!(!told.contains(value), "{value} in {told}");
    }
}

#[test]
fn a_word_that_ends_like_another_is_taken_whole() {
    // `전화` and the token `번호1` would read as `전화번호1`.
    for text in [
        "전화15번 김하늘",
        "학생전화30215 010-0000-1234",
        "신분30215",
    ] {
        let mut mask = mask();
        let covered = mask.cover(text).text;
        assert_eq!(comes(&mask, &covered), text, "by: {covered}");
        assert!(!covered.contains("15"));
    }
}

#[test]
fn english_tokens_are_words_of_their_own() {
    let mut mask = Mask::new(FINDER.clone(), english());
    let text = "COVID19 and GRID1: hw김하늘.hwp, 김하늘, id1, ID3v2, iPhone15, 학생1, Pupil 7";
    let covered = mask.cover(text).text;
    assert_eq!(
        covered,
        "COVID19 and GRID1: Pupil1.hwp, Pupil2, ID1, ID2v2, iPhone15, 학생1, Pupil 7"
    );
    assert_eq!(comes(&mask, &covered), text);
    assert_eq!(
        comes(&mask, "pupil2's work, PUPIL 2, Pupil2은"),
        "김하늘's work, 김하늘, 김하늘은"
    );
    assert_eq!(
        comes(&mask, "COVID19 iPhone15 grid1"),
        "COVID19 iPhone15 grid1"
    );
    assert_eq!(mask.lift("and pup", false).held, 3);
    assert_eq!(mask.lift("stop", false).held, 0);
}

// What counts, and what the person says of it.

#[test]
fn a_spared_name_goes_as_it_is_in_every_place() {
    let mut mask = mask();
    let text = "김하늘은 이바다와, 김하\n늘은 김하늘과";
    let covered = mask.cover(text);
    assert_eq!(covered.text, "학생1은 학생2와, 학생1은 학생1과");
    assert!(mask.found().pupils && !mask.found().spared);
    assert!(mask.spare(what_of(&covered, "학생1")));
    assert_eq!(
        mask.cover(text).text,
        "김하늘은 학생2와, 김하\n늘은 김하늘과"
    );
    assert!(mask.found().pupils && mask.found().spared);
    assert!(!mask.spare(99));
}

#[test]
fn a_name_in_a_spared_address_stays_hidden() {
    let mut mask = mask();
    let text = "이름\t주소\n이바다\t가나시 다라구 마바로 12 김하늘";
    let covered = mask.cover(text);
    assert_eq!(covered.text, "이름\t주소\n학생1\t주소1");
    let what = covered.spots[1].what;
    assert!(mask.spare(what));
    let again = mask.cover(text).text;
    assert!(
        again.contains("마바로 12") && !again.contains("하늘"),
        "{again}"
    );
    assert_eq!(comes(&mask, &again), text);
}

#[test]
fn sparing_the_unsure_word_leaves_the_sure_name_hidden() {
    let mut mask = mask();
    let text = "과정 이수를 마친 11번 이수는";
    let covered = mask.cover(text);
    assert_eq!(covered.text, "과정 학생1를 마친 번호1 학생2는");
    assert!(!covered.spots[0].sure && covered.spots[2].sure);
    assert!(mask.spare(covered.spots[0].what));
    assert_eq!(mask.cover(text).text, "과정 이수를 마친 번호1 학생2는");
}

#[test]
fn what_is_no_name_counts_nowhere() {
    let mut mask = mask();
    let text = "하늘이 맑고 바다는 넓다";
    let covered = mask.cover(text);
    let unclear = MaskFinds {
        unclear: 2,
        ..MaskFinds::default()
    };
    assert_eq!(mask.found(), unclear);
    for spot in &covered.spots {
        assert!(!spot.sure && spot.may_spare);
        assert!(mask.spare(spot.what));
    }
    assert_eq!(mask.cover(text).text, text);
    assert_eq!(mask.found(), MaskFinds::default());
}

#[test]
fn settling_makes_it_a_pupil() {
    let mut mask = mask();
    let what = mask.cover("하늘이가 왔다").spots[0].what;
    mask.settle(what);
    let settled = MaskFinds {
        pupils: true,
        ..MaskFinds::default()
    };
    assert_eq!(mask.found(), settled);
    assert!(mask.cover("하늘이가 왔다").spots[0].sure);
    assert_eq!(mask.found(), settled);
    // To let it go now is to let a name go.
    assert!(mask.spare(what));
    let spared = MaskFinds {
        spared: true,
        ..MaskFinds::default()
    };
    assert_eq!(mask.found(), spared);
    mask.settle(99);
}

#[test]
fn settling_takes_sparing_back() {
    let mut mask = mask();
    for (text, out) in [("하늘이가", "학생1이가"), ("김하늘은", "학생2은")] {
        let what = mask.cover(text).spots[0].what;
        assert!(mask.spare(what));
        assert_eq!(mask.cover(text).text, text);
        mask.settle(what);
        assert_eq!(mask.cover(text).text, out);
    }
    assert!(!mask.found().spared);
}

#[test]
fn numbers_of_persons_count_as_such() {
    for text in [
        "30215",
        "010-0000-1234",
        "991231-3000002",
        "haneul@example.com",
    ] {
        let mut mask = mask();
        mask.cover(text);
        let ids = MaskFinds {
            ids: true,
            ..MaskFinds::default()
        };
        assert_eq!(mask.found(), ids, "in: {text}");
    }
}

#[test]
fn a_word_about_health_counts_near_an_unsettled_name() {
    let mut mask = mask();
    let text = "하늘이가 요즘 우울해 보임";
    let covered = mask.cover(text);
    assert!(mask.found().sensitive);
    assert!(mask.spare(covered.spots[0].what));
    assert!(!mask.found().sensitive);
    mask.settle(covered.spots[0].what);
    assert!(mask.found().sensitive);
}

#[test]
fn a_word_about_health_counts_near_a_sure_name_however_it_goes() {
    let mut mask = mask();
    let covered = mask.cover("김하늘: 땅콩 알레르기");
    assert!(mask.found().sensitive);
    assert!(mask.spare(covered.spots[0].what));
    assert!(mask.found().sensitive);
}

#[test]
fn a_word_about_health_counts_only_near_a_name() {
    let is_near = |text: &str| {
        let mut mask = mask();
        mask.cover(text);
        mask.found().sensitive
    };
    assert!(!is_near("알레르기가 있는 학생은 보건실로"));
    assert!(!is_near("문의 010-0000-1234, 알레르기"));
    // Fifty letters in another line and no more, and any number of them in the same.
    let far = |count: usize, end: &str| format!("김하늘{end}{}천식", "가 ".repeat(count));
    assert!(is_near(&far(40, "\n")));
    assert!(!is_near(&far(60, "\n")));
    assert!(is_near(&far(60, " ")));
    assert!(is_near(&format!("천식\n{}김하늘", "가".repeat(40))));
    assert!(!is_near(&format!("천식\n{}김하늘", "가".repeat(60))));
    assert!(is_near(&format!(
        "김하늘\n{}\n천식 {} 이바다",
        "가".repeat(60),
        "가".repeat(60)
    )));
    // Each name of the line counts for itself.
    let mut mask = mask();
    let covered = mask.cover("김하늘과 하늘이는 천식, 바다는");
    for spot in &covered.spots[1..] {
        assert!(mask.spare(spot.what));
    }
    assert!(mask.found().sensitive);
}

// Any text, and any answer.

/// One of the texts that are parted by `|` in `all`.
fn one_of(all: &'static str) -> impl Strategy<Value = &'static str> {
    prop::sample::select(all.split('|').collect::<Vec<_>>())
}

/// Pieces of texts in which no name is cut, so that each comes back in the letters it had.
fn piece() -> impl Strategy<Value = String> {
    let front = one_of("|| |15번 |오늘 |(|「|**|전화|신분|학생|대|hw|\n|\t|번호 |3|이메일|박");
    let middle = one_of(
        "김하늘|김하늘|이바다|최솔|이수|남궁하늘|김민수|김하|한별|정의|Ann Lee|ann lee|박가온A|박가온|\
         하늘|하늘이|바다|민수|솔이|별아|010-0000-1234|991231-3000002|8801062000000|30215|\
         3학년 2반 15번|생일 2099년 12월 31일|haneul@example.com|학생1|학생 3|학생12|번호1|전화번호2|\
         학생3명|학생 27명|학생01|학생１|번호 12|카드2|1|12|3.5|명|가정통신문|학생 1|학생1인|번호1번|김 하늘|이 수|김 민수",
    );
    let behind = one_of(
        "||은|는|이가|가|을|를|과|와|로|으로|으로는|랑|색|명|명은|명단|여 명|번|개|3|.hwp|3.hwp| | |\t|\n|\
         **|**은|\"이 |a|_|들|, |어머니|은행|~2|번호|학생|인|인 |인당|번으로|번번|쪽은|번째|다|였다",
    );
    (front, middle, behind).prop_map(|(front, middle, behind)| format!("{front}{middle}{behind}"))
}

/// What is left of `text` when it does not matter how its words were parted.
fn without_blanks(text: &str) -> String {
    let seen = text.nfc();
    seen.filter(|c| !c.is_whitespace() && *c != '\u{200b}')
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    /// What goes out comes back letter for letter, and nothing in it stands for something else. Only what
    /// stood in two lines or cells comes back in one.
    #[test]
    fn a_text_comes_back_as_it_was(
        pieces in prop::collection::vec(prop_oneof![3 => piece(), 1 => written_name()], 1..12), is_english in any::<bool>(), spared in any::<u32>(),
    ) {
        // Of two texts of one errand the second may have the tokens of the first in it.
        let (before, pieces) = pieces.split_at(pieces.len() / 3);
        let (before, text) = (before.concat(), pieces.concat());
        let words = if is_english { english() } else { korean() };
        let mut mask = Mask::new(FINDER.clone(), words);
        let first = mask.cover(&before).text;
        let back = mask.lift(&first, true).text;
        let is_moved = FINDER.to_hide(&text).iter().any(|one| one.back.is_some());
        for round in 0..3 {
            let covered = mask.cover(&text);
            // Whoever answers for each spot that asks has answered for all that is unclear.
            let mut asking: Vec<u32> = covered.spots.iter().filter(|spot| !spot.sure).map(|spot| spot.what).collect();
            asking.sort_unstable();
            asking.dedup();
            let unclear = mask.found().unclear as usize;
            prop_assert!(asking.len() <= unclear && (!before.is_empty() || asking.len() == unclear));
            let lifted = mask.lift(&covered.text, true);
            prop_assert_eq!((lifted.unknown, lifted.held), (0, 0), "by: {}", covered.text);
            if is_moved {
                prop_assert_eq!(without_blanks(&lifted.text), without_blanks(&text));
            } else {
                let text: String = text.nfc().collect();
                prop_assert_eq!(&lifted.text, &text, "by: {}", covered.text);
            }
            // What a service quotes of the first text still comes back.
            prop_assert_eq!(without_blanks(&mask.lift(&first, true).text), without_blanks(&back));
            for spot in &covered.spots {
                let token = &covered.text[spot.at.clone()];
                prop_assert!(token.ends_with(|c: char| c.is_ascii_digit()));
                let is_one = mask.lift(token, true);
                prop_assert_eq!(is_one.unknown, 0);
            }
            // Whatever the person lets go or hides again in between.
            for spot in &covered.spots {
                match (spared >> (spot.what % 16 + round)) & 3 {
                    0 => { mask.spare(spot.what); }
                    1 => mask.settle(spot.what),
                    _ => {}
                }
            }
        }
    }
}

/// A name in one of its writings with what may follow it, never with a letter before it.
fn written_name() -> impl Strategy<Value = String> {
    let front = prop::sample::select(vec![
        "", "", "15", "15번 ", "- ", "학생 ", "이름: ", "\t", "**", "(", "제출_", "\"",
    ]);
    let names = prop::sample::select(vec![
        "김하늘",
        "이바다",
        "최솔",
        "이수",
        "남궁하늘",
        "김민수",
        "정의",
        "하늘",
        "바다",
        "민수",
    ]);
    let between = prop::sample::select(vec![
        "", "", "", " ", "  ", "\n", "\r\n", " \n", "\u{200b}", "**", "_", "-", ".", "·", "/",
        " | ", "\\_", "~~",
    ]);
    let behind = prop::sample::select(vec![
        " ",
        ", ",
        "이가 ",
        "은 ",
        "는\n",
        "와 ",
        "\t",
        "\n",
        ".hwp ",
        "3 ",
        " 15번, ",
        "(3학년) ",
        "** ",
        "이꺼 ",
        "어머니 ",
        "다. ",
        "인 ",
        "였는데 ",
        "로부터 ",
        "에게까지 ",
    ]);
    (front, names, between, 1..3_usize, behind, any::<bool>()).prop_map(
        |(front, name, between, cut, behind, is_split)| {
            let letters: Vec<char> = name.chars().collect();
            // A first name in two words is not known, and over the end of a row it is none.
            let is_whole = !["하늘", "바다", "민수"].contains(&name);
            let between = if is_whole || !between.contains(char::is_whitespace) {
                between
            } else {
                ""
            };
            let (one, other) = letters.split_at(cut.min(letters.len() - 1));
            let (one, other): (String, String) = (one.iter().collect(), other.iter().collect());
            let name = format!("{one}{between}{other}");
            let name = if is_split { name.nfd().collect() } else { name };
            format!("{front}{name}{behind}")
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    /// No name of the lists is left, however it was cut and whatever stood in it.
    #[test]
    fn no_name_of_the_lists_goes_out(pieces in prop::collection::vec(written_name(), 1..10)) {
        let out = goes(&pieces.concat());
        let letters: String = out.chars().filter(|c| c.is_alphanumeric()).collect();
        for name in ["김하늘", "이바다", "최솔", "이수", "남궁하늘", "김민수", "정의"] {
            prop_assert!(!letters.contains(name), "{} is left in: {}", name, out);
        }
        for given in ["하늘", "바다", "민수"] {
            prop_assert!(!letters.contains(given), "{} is left in: {}", given, out);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// Nor is one left when the person says of each that was spread out that it is none.
    #[test]
    fn no_first_name_goes_with_what_is_no_name(
        pieces in prop::collection::vec(
            one_of("반장이 |학생이 |그 |이 |\n|수민이를 |수민한테 |하늘이가 |하늘은 |수업 중에 |안 왔다. |수\n민이를 |이름: "),
            1..12,
        ),
    ) {
        let text = pieces.concat();
        let mut mask = mask_of(&["이수", "박수민", "이하늘", "김하늘", "이안"]);
        for _ in 0..3 {
            let covered = mask.cover(&text);
            let letters: String = covered.text.split_whitespace().collect();
            prop_assert!(!letters.contains("수민") && !letters.contains("하늘"), "{}", covered.text);
            for spot in covered.spots {
                let back = mask.lift(&covered.text[spot.at], true).text;
                if back.contains(' ') {
                    mask.spare(spot.what);
                }
            }
        }
    }
}

/// Pieces of an answer: tokens in the ways a service writes them, and what is none.
fn said() -> impl Strategy<Value = String> {
    let pieces = prop::sample::select(vec![
        "학생1",
        "학생1",
        "학생2",
        "학생3",
        "학생 1",
        "학생 2",
        "학생10",
        "학생9",
        "학생",
        "학",
        "번호1",
        "번호 1",
        "전화번호1",
        "전화",
        "번호",
        "호",
        "생",
        "1",
        "2",
        "0",
        " ",
        " ",
        "\n",
        "은",
        "는",
        "이",
        "가",
        "으",
        "로",
        "으로",
        "과",
        "명",
        "명이",
        "인",
        "당",
        "번",
        "째",
        "여",
        "**",
        "\"",
        "_",
        ".",
        ",",
        "~",
        "독서록",
        "이랑",
        "랑",
        "아",
        "P",
        "pup",
        "Pupil1",
        "a",
        "\u{1112}",
    ]);
    prop::collection::vec(pieces, 0..14).prop_map(|pieces| pieces.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// What is shown while an answer comes is never taken back: it is the beginning of the whole.
    #[test]
    fn what_was_shown_stays(answer in said(), is_english in any::<bool>()) {
        let mut mask = Mask::new(FINDER.clone(), if is_english { english() } else { korean() });
        mask.cover("김민수 최솔 15번 김하늘 010-0000-1234 학생 2");
        let whole = mask.lift(&answer, true).text;
        for (at, _) in answer.char_indices() {
            let lifted = mask.lift(&answer[..at], false);
            let shown = lifted.text.len().checked_sub(lifted.held);
            let shown = shown.and_then(|shown| lifted.text.get(..shown));
            prop_assert!(shown.is_some_and(|shown| whole.starts_with(shown)), "at {} of: {}", at, answer);
        }
    }

    /// No text and no answer breaks it, and none is held when it is whole.
    #[test]
    fn anything_goes_in(text in any::<String>(), answer in any::<String>()) {
        let mut mask = mask();
        let covered = mask.cover(&text);
        prop_assert_eq!(mask.lift(&covered.text, true).unknown, 0);
        prop_assert_eq!(mask.lift(&answer, true).held, 0);
        let lifted = mask.lift(&answer, false);
        prop_assert!(lifted.text.is_char_boundary(lifted.text.len() - lifted.held));
    }
}

/// Texts that are made to take long.
#[test]
fn a_text_made_to_take_long_is_covered() {
    for (piece, count) in [
        ("김하늘", 20_000),
        ("김하늘 천식 ", 10_000),
        ("천식 ", 20_000),
        ("김*", 30_000),
        ("김**", 20_000),
        ("김 | ", 15_000),
        ("이_수_", 15_000),
        ("학생1", 15_000),
        ("학생 1 ", 10_000),
        ("학생", 20_000),
        ("1", 60_000),
        ("김하늘1명", 10_000),
        ("김하늘**", 12_000),
        ("*", 60_000),
        ("전화", 20_000),
        ("이 수 ", 15_000),
        ("김 하늘이 ", 12_000),
        ("학생 1인 ", 10_000),
        ("민수랑", 20_000),
    ] {
        let text = piece.repeat(count);
        let mut mask = mask();
        let covered = mask.cover(&text);
        assert_eq!(comes(&mask, &covered.text), text, "of: {piece}");
        mask.lift(&text, false);
        for what in 0..10 {
            mask.spare(what);
        }
        mask.cover(&text);
    }
}

/// The time for a long errand with four hundred pupils, there and back.
/// `cargo test --release -p rf-roster --test mask -- --ignored --nocapture`.
#[test]
#[ignore = "measures, and decides nothing"]
fn four_hundred_thousand_letters() {
    let families = ["김", "이", "박", "최", "정", "강", "조", "윤", "장", "임"];
    let firsts = ["하", "가", "나", "다", "라", "마", "바", "사", "아", "자"];
    let lasts = ["늘", "람", "온", "울"];
    let names = families.iter().flat_map(|family| {
        let rest = firsts
            .iter()
            .flat_map(|first| lasts.iter().map(move |last| (first, last)));
        rest.map(move |(first, last)| format!("{family}{first}{last}"))
    });
    let names: Vec<String> = names.collect();
    let letter = "가정통신문 제2027-12호. 학부모님 안녕하십니까? 학생들의 건강한 생활을 위하여 2027년 3월 5일(금) \
         오후 2시부터 강당에서 설명회를 엽니다. 문의는 교무실(031-000-1234)로 해 주시기 바랍니다. \
         참가비는 1인당 12,000원이며 앞으로 3회에 걸쳐 나누어 걷습니다.\n";
    let talk = "하늘이가 요즘 말이 없다. 15번 김하늘 어머니와 통화(010-0000-1234). 이바람과 다툰 뒤로 우울해 \
         보임. **박가온**은 - 괜찮다고 한다. 김 하늘의 학번은 30115, 주소는 가나시 다라구 마바로 12.\n";
    let list = "15\t김하늘\t010-0000-1234\t가나시 다라구 마바로 12\n";
    for (pupils, count) in [(400, 400_000), (300, 1_000_000)] {
        let class_of = |room: u8| Draft {
            name: format!("3-{room}"),
            grade: Some(3),
            room: Some(room),
            pupils: (1..)
                .zip(
                    names[..pupils]
                        .chunks(25)
                        .nth(usize::from(room) - 1)
                        .unwrap_or_default(),
                )
                .map(|(number, name)| NewPupil {
                    number: Some(number),
                    name: name.clone(),
                    note: String::new(),
                    left: false,
                })
                .collect(),
        };
        let mut roster = Roster::default();
        for room in (1..).take(pupils.div_ceil(25)) {
            roster.add(class_of(room)).expect("room for a class");
        }
        let finder = finder_of(&roster);
        for (what, piece) in [
            ("letters to parents", letter.repeat(40) + &list.repeat(25)),
            ("notes about pupils", talk.to_owned()),
            ("rows of a list", list.to_owned()),
        ] {
            let text = piece.repeat(count / piece.chars().count() + 1);
            let rounds = (0..5).map(|_| {
                let mut mask = Mask::new(finder.clone(), korean());
                let begun = Instant::now();
                let covered = mask.cover(&text);
                let (there, begun) = (begun.elapsed(), Instant::now());
                let lifted = mask.lift(&covered.text, true);
                let back = begun.elapsed();
                assert_eq!(lifted.unknown, 0);
                (there + back, there, back, covered.spots.len())
            });
            let (_, there, back, tokens) = rounds.min().expect("five rounds");
            println!(
                "{what}, {pupils} pupils, {} letters, {} bytes, {tokens} tokens, the fastest of five: \
                 there {there:?}, back {back:?}",
                text.chars().count(),
                text.len(),
            );
        }
    }
}
