//! Numbers of persons, phones, cards, addresses and birthdays in texts, and what is hidden before a text
//! goes to somebody else. All names, numbers and addresses are invented: the birthdays are in 2099, the
//! phones have a group that nobody has, and the card is the one that everybody tests with.

use std::cell::Cell;
use std::fmt::Write as _;
use std::time::Instant;

use proptest::prelude::*;
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::personal::{Day, Finder, Grade, Hit, Kind, Layout, ToHide, masked};
use rf_roster::{Roster, Who};
use unicode_normalization::UnicodeNormalization as _;

const TODAY: Day = day(2100, 1, 1);
/// Since this day the last digit of a number checks nothing.
const CHANGE: Day = day(2020, 10, 1);

const fn day(year: i16, month: u8, day: u8) -> Day {
    Day { year, month, day }
}

fn roster() -> Roster {
    let pupils = [
        (1, "한별"),
        (2, "이바다"),
        (3, "최솔"),
        (7, "남궁하늘"),
        (9, "김민수"),
        (11, "이수"),
        (12, "정의"),
        (14, "김하"),
        (15, "김하늘"),
    ];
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
    roster
}

fn finder() -> Finder {
    Finder::new(&roster(), TODAY, CHANGE)
}

fn name_of(kind: Kind) -> String {
    match kind {
        Kind::Name(_) => "Name".to_owned(),
        kind => format!("{kind:?}"),
    }
}

/// What was found, a line each: `Mobile Sure 010-0000-1234`. Names are left out, and lists of them.
fn lines(hits: &[Hit], text: &str) -> Vec<String> {
    let hits = hits
        .iter()
        .filter(|hit| !matches!(hit.kind, Kind::Name(_) | Kind::List(_)));
    hits.map(|hit| {
        format!(
            "{} {:?} {}",
            name_of(hit.kind),
            hit.grade,
            &text[hit.at.clone()]
        )
    })
    .collect()
}

fn found(text: &str) -> Vec<String> {
    lines(&finder().find(text, Layout::Text, &|| false), text)
}

/// The same for the rows of a sheet.
fn in_cells(text: &str) -> Vec<String> {
    let layout = Layout::Cells { heads: &[text] };
    lines(&finder().find(text, layout, &|| false), text)
}

#[track_caller]
fn is(text: &str, all: &[&str]) {
    assert_eq!(found(text), all, "in: {text}");
}

#[track_caller]
fn is_in_cells(text: &str, all: &[&str]) {
    assert_eq!(in_cells(text), all, "in: {text}");
}

#[test]
fn a_number_with_its_check_is_sure() {
    is("991231-3000002", &["Resident Sure 991231-3000002"]);
    is(
        "번호는 991231-3000002입니다",
        &["Resident Sure 991231-3000002"],
    );
    is("991231 - 3000002", &["Resident Sure 991231 - 3000002"]);
}

#[test]
fn a_birth_after_the_change_needs_no_check() {
    is("991231-3000003", &["Resident Sure 991231-3000003"]);
}

#[test]
fn a_failed_check_before_the_change_asks() {
    let finder = Finder::new(&roster(), TODAY, day(2099, 12, 31));
    let of = |finder: &Finder, text: &str| lines(&finder.find(text, Layout::Text, &|| false), text);
    assert_eq!(
        of(&finder, "991231-3000003"),
        ["Resident Sure 991231-3000003"]
    );
    let later = Finder::new(&roster(), TODAY, TODAY);
    assert_eq!(
        of(&later, "991231-3000003"),
        ["Resident Ask 991231-3000003"]
    );
    assert_eq!(
        of(&later, "991231-3000002"),
        ["Resident Sure 991231-3000002"]
    );
    assert_eq!(
        of(&later, "주민등록번호 991231-3000003"),
        ["Resident Sure 991231-3000003"]
    );
}

#[test]
fn no_such_day_is_no_number() {
    for text in [
        "991331-3000000",
        "990229-3000000",
        "990431-3000000",
        "990100-3000000",
        // Nobody who was born before 1900 is in a list.
        "991231-9000000",
        "991231-0000000",
    ] {
        is(text, &[]);
    }
}

#[test]
fn a_birth_to_come_is_none() {
    let finder = Finder::new(&roster(), day(2027, 1, 1), CHANGE);
    for text in [
        "991231-3000002",
        "991231-3000003",
        "991231-7000005",
        "주민등록번호 9912313000002",
        "991231-3******",
        "생년월일 2099. 12. 31.",
    ] {
        assert!(
            finder.find(text, Layout::Text, &|| false).is_empty(),
            "{text}"
        );
    }
}

#[test]
fn bare_digits_need_a_check_and_a_label() {
    is(
        "주민등록번호 9912313000002",
        &["Resident Sure 9912313000002"],
    );
    is("9912313000002", &["Resident Ask 9912313000002"]);
    is("9912313000003", &["Resident Bare 9912313000003"]);
    let later = Finder::new(&roster(), TODAY, TODAY);
    let text = "주민등록번호 9912313000003";
    assert_eq!(
        lines(&later.find(text, Layout::Text, &|| false), text),
        ["Resident Ask 9912313000003"]
    );
}

#[test]
fn bare_digits_in_the_line_of_a_pupil_ask() {
    is("김하늘\t9912313000003", &["Resident Ask 9912313000003"]);
    is("9912313000003 김하늘", &["Resident Ask 9912313000003"]);
    is("김하늘\n9912313000003", &["Resident Bare 9912313000003"]);
    is("김하늘\t8801062000000", &["Resident Ask 8801062000000"]);
    is(
        "물품 번호 9912313000003 김하늘",
        &["Resident Bare 9912313000003"],
    );
}

#[test]
fn a_barcode_is_bare() {
    is("8801062000000", &["Resident Bare 8801062000000"]);
    is("바코드 8801062000000", &["Resident Bare 8801062000000"]);
    is(
        "법인등록번호 110111-3000003",
        &["Resident Bare 110111-3000003"],
    );
    is(
        "법인등록번호: 110111-3000003, 주민등록번호: 991231-3000002",
        &[
            "Resident Bare 110111-3000003",
            "Resident Sure 991231-3000002",
        ],
    );
}

#[test]
fn a_word_for_a_company_counts_for_its_own_number() {
    for (text, number) in [
        (
            "사업자등록번호 000-00-00000, 대표자 이바다(991231-3000002)",
            "991231-3000002",
        ),
        (
            "사업자등록번호: 000-00-00000\n대표자: 이바다 (991231-3000002)",
            "991231-3000002",
        ),
        // The last digit of this one is not what it should be, and need not be.
        (
            "사업자등록번호 000-00-00000, 대표자 이바다(991231-3000003)",
            "991231-3000003",
        ),
        (
            "대표자 이바다 991231-3000003, 사업자등록번호 000-00-00000",
            "991231-3000003",
        ),
    ] {
        is(text, &[&format!("Resident Sure {number}")]);
    }
    // With nothing between them the sum says more than the word.
    is(
        "사업자 이바다 991231-3000002",
        &["Resident Ask 991231-3000002"],
    );
    is(
        "110111-3000003(법인등록번호)",
        &["Resident Bare 110111-3000003"],
    );
    is(
        "법인등록번호(13자리) 110111-3000003",
        &["Resident Bare 110111-3000003"],
    );
    is(
        "사업자등록번호 000-00-00000 농협 3020000000011",
        &["Account Ask 3020000000011"],
    );
}

#[test]
fn a_foreigners_number_has_its_own_check() {
    is("991231-7000005", &["Foreigner Sure 991231-7000005"]);
    let later = Finder::new(&roster(), TODAY, TODAY);
    let of = |text: &str| lines(&later.find(text, Layout::Text, &|| false), text);
    assert_eq!(of("991231-7000005"), ["Foreigner Sure 991231-7000005"]);
    // What would be right for somebody from here.
    assert_eq!(of("991231-7000003"), ["Foreigner Ask 991231-7000003"]);
    assert_eq!(
        of("외국인등록번호 991231-7000003"),
        ["Foreigner Sure 991231-7000003"]
    );
}

#[test]
fn a_masked_number_is_told_mildly() {
    for number in [
        "991231-3******",
        "991231-3●●●●●●",
        "991231-3XXXXXX",
        "991231-*******",
        "991231-3○○○○○○",
    ] {
        is(
            &format!("번호 {number} 끝"),
            &[&format!("ResidentMasked Ask {number}")],
        );
    }
    is(
        "주민등록번호 앞자리 991231-3",
        &["ResidentMasked Ask 991231-3"],
    );
    is("991231-3", &[]);
}

#[test]
fn a_longer_number_holds_none() {
    is("2026-991231-30000001", &[]);
    is("991231-30000021", &[]);
    is("1991231-3000002", &[]);
    is("991231-3000002-1", &[]);
    is("A991231-3000002", &[]);
    is("99123130000021", &[]);
}

#[test]
fn mobiles_in_each_form() {
    for number in [
        "010-0000-1234",
        "01000001234",
        "010 0000 1234",
        "010.0000.1234",
        "010·0000·1234",
        "010~0000~1234",
        "010)0000-1234",
        "010/0000/1234",
        "010_0000_1234",
        "+82 10-0000-1234",
        "+82-10-0000-1234",
        "+821000001234",
        "+82 (0)10-0000-1234",
        "+82 010-0000-1234",
        "011-000-1234",
        "016-0000-1234",
    ] {
        is(number, &[&format!("Mobile Sure {number}")]);
        let inside = format!("연락은 {number}번으로");
        is(&inside, &[&format!("Mobile Sure {number}")]);
    }
    is("Tel010-0000-1234", &["Mobile Sure 010-0000-1234"]);
    is("HP.010-0000-1234", &["Mobile Sure 010-0000-1234"]);
    // At the foot of a letter and on a card a letter and a dot say what it is.
    for front in ["T.", "M.", "H.", "C.P.", "t. "] {
        is(
            &format!("{front}010.0000.1234"),
            &["Mobile Sure 010.0000.1234"],
        );
    }
    is("T.02.000.1234", &["Phone Sure 02.000.1234"]);
    is("한별.010.0000.1234.hwp", &["Mobile Sure 010.0000.1234"]);
    is("0110001234", &["Mobile Ask 0110001234"]);
    is("휴대폰 0110001234", &["Mobile Sure 0110001234"]);
    // They stand in the examples of forms.
    is("010-0000-0000", &["Mobile Bare 010-0000-0000"]);
    is("010-1234-5678", &["Mobile Bare 010-1234-5678"]);
}

#[test]
fn a_mobile_with_the_number_of_the_country_needs_no_plus() {
    is("김하늘 82-10-0000-1234", &["Mobile Sure 82-10-0000-1234"]);
    is("82)10-0000-1234", &["Mobile Sure 82)10-0000-1234"]);
    is("821000001234", &["Mobile Ask 821000001234"]);
    is("휴대폰 821000001234", &["Mobile Sure 821000001234"]);
    is("보호자: 82 31 000 1234", &["Phone Sure 82 31 000 1234"]);
    // A spreadsheet takes the plus away from what was typed.
    is_in_cells("한별\t821000001234", &["Mobile Ask 821000001234"]);
    is_in_cells(
        "이름\t보호자\n한별\t821000001234\n이바다\t82310001234",
        &["Mobile Sure 821000001234", "Phone Sure 82310001234"],
    );
    // And these count with the others of their column.
    is_in_cells(
        "한별\t821000001234\n이바다\t821000001235\n최솔\t1000001236",
        &[
            "Mobile Ask 821000001234",
            "Mobile Ask 821000001235",
            "Mobile Ask 1000001236",
        ],
    );
    hides("821000001234", &["Mobile Ask 821000001234"]);
    // Nobody says that these are phones, and the last one is an account.
    is("82310001234", &[]);
    is("82-31-000-1234", &[]);
    is("1821000001234", &[]);
    is("계좌번호 821000001234", &["Account Sure 821000001234"]);
}

#[test]
fn a_phone_inside_a_longer_number_is_none() {
    for text in [
        "2026010000012345",
        "010-0000-12345",
        "1010-0000-1234",
        "010-0000-1234-5",
        "3010-0000-1234",
        "X010-0000-1234",
        "0.01000001234",
        "3.010.0000.1234",
        "010.0000.1234.5",
    ] {
        assert!(
            !found(text)
                .iter()
                .any(|line| line.starts_with("Mobile") || line.starts_with("Phone")),
            "{text}: {:?}",
            found(text)
        );
    }
}

#[test]
fn a_phone_of_a_house_needs_a_sign() {
    is("전화 031-000-1234", &["Phone Sure 031-000-1234"]);
    is("보호자: 031-000-1234", &["Phone Sure 031-000-1234"]);
    is("031)000-1234", &["Phone Sure 031)000-1234"]);
    is("(031) 000-1234", &["Phone Sure (031) 000-1234"]);
    is("(031)-000-1234", &["Phone Sure (031)-000-1234"]);
    is("02-000-1234", &["Phone Ask 02-000-1234"]);
    is("070-0000-1234", &["Phone Ask 070-0000-1234"]);
    is("0505-000-1234", &["Phone Ask 0505-000-1234"]);
    is("0310001234", &["Phone Bare 0310001234"]);
    is("연락처 0310001234", &["Phone Sure 0310001234"]);
    is("☎ 031-000-1234", &["Phone Sure 031-000-1234"]);
    is("+82-31-000-1234", &["Phone Ask +82-31-000-1234"]);
}

#[test]
fn an_office_phone_is_folded() {
    is("교무실 031)000-1234", &["Phone Office 031)000-1234"]);
    is(
        "전화번호 (031)000-1234 / 팩스번호 (031)000-1235",
        &["Phone Office (031)000-1234", "Phone Office (031)000-1235"],
    );
    // A pupil between them, or somebody at home, and it is no office's.
    is(
        "담당 교사가 김하늘 031-000-1234 적음",
        &["Phone Ask 031-000-1234"],
    );
    is(
        "교무실 안내, 보호자 031-000-1234",
        &["Phone Sure 031-000-1234"],
    );
}

#[test]
fn what_the_school_wrote_down_is_its_own() {
    let mut roster = roster();
    for ours in [
        "031-000-1234",
        "School@Example.com",
        "가나시 다라구 마바로 12",
        "010-0000-9999",
    ] {
        roster.ours.push(ours.to_owned());
    }
    let finder = Finder::new(&roster, TODAY, CHANGE);
    for text in [
        "전화 031)000-1234",
        "(031)000-1234",
        "+82-31-000-1234",
        "0310001234",
        "school@example.com",
        "주소: 사아도 가나시 다라구 마바로 12",
        "010 0000 9999",
    ] {
        let hits = finder.find(text, Layout::Text, &|| false);
        assert_eq!(hits.len(), 1, "{text}");
        assert_eq!(hits[0].grade, Grade::Office, "{text}");
        // An AI gets none of it all the same.
        assert_eq!(finder.to_hide(text).len(), 1, "{text}");
    }
    let text = "전화 031)000-1235";
    assert_eq!(
        finder.find(text, Layout::Text, &|| false)[0].grade,
        Grade::Sure
    );
}

#[test]
fn a_document_number_like_a_phone_is_none() {
    is("02-2026-0305", &[]);
    is("문서번호 02-2026-0305", &[]);
    is("전화 02-2026-0305", &["Phone Sure 02-2026-0305"]);
    is("교육과정과-00000 (2026. 3. 5.)", &[]);
    is("979-11-00000-00-0", &[]);
    is("1,234,000원", &[]);
    is("[4국01-02]", &[]);
    is("000-00-00000", &[]);
}

#[test]
fn mails_are_found_and_those_of_offices_folded() {
    is("haneul@example.com", &["Email Sure haneul@example.com"]);
    is(
        "메일은 haneul.k+a@mail.example.com입니다.",
        &["Email Sure haneul.k+a@mail.example.com"],
    );
    is("haneul@example.com.", &["Email Sure haneul@example.com"]);
    is("haneul @ example.com", &["Email Sure haneul @ example.com"]);
    is("haneul@\nexample.com", &["Email Sure haneul@\nexample.com"]);
    is(
        "haneul@example.\ncom 으로",
        &["Email Sure haneul@example.\ncom"],
    );
    is(
        "haneul@example.com.\nhello",
        &["Email Sure haneul@example.com"],
    );
    is(
        "ｈａｎｅｕｌ＠ｅｘａｍｐｌｅ．ｃｏｍ",
        &["Email Sure ｈａｎｅｕｌ＠ｅｘａｍｐｌｅ．ｃｏｍ"],
    );
    is(
        "haneul@example.go.kr",
        &["Email Office haneul@example.go.kr"],
    );
    is("haneul@korea.kr", &["Email Office haneul@korea.kr"]);
    is("haneul@notkorea.kr", &["Email Sure haneul@notkorea.kr"]);
    is("haneul@example", &[]);
    is("@example.com", &[]);
    is("사과 3개 @ 500원", &[]);
}

#[test]
fn a_card_needs_luhn() {
    is("4111-1111-1111-1111", &["Card Sure 4111-1111-1111-1111"]);
    is("4111-1111-1111-1112", &[]);
    is("4111 1111 1111 1111", &["Card Ask 4111 1111 1111 1111"]);
    is("4111111111111111", &["Card Ask 4111111111111111"]);
    is("카드 4111111111111111", &["Card Sure 4111111111111111"]);
    is("4111-1111 1111-1111", &[]);
    is("2023 2024 2025 2026", &[]);
    is("4111 1111 1111 1111 1111", &[]);
    is("41111111111111110", &[]);
}

#[test]
fn a_licence_is_sure_with_its_word() {
    is("11-00-000000-00", &["Licence Ask 11-00-000000-00"]);
    is(
        "운전면허 11-00-000000-00",
        &["Licence Sure 11-00-000000-00"],
    );
    is("운전면허번호 110000000000", &["Licence Sure 110000000000"]);
    is("면허번호 가나 00-000000-00", &["Licence Sure 00-000000-00"]);
    is("110000000000", &[]);
    is("99-00-000000-00", &[]);
}

#[test]
fn an_account_needs_a_word() {
    is("000-00-0000-000", &[]);
    is("계좌 000-00-0000-000", &["Account Sure 000-00-0000-000"]);
    is(
        "000-00-0000-000 (예금주 김하늘)",
        &["Account Sure 000-00-0000-000"],
    );
    is("국민은행 000-00-0000-000", &["Account Ask 000-00-0000-000"]);
    is(
        "농협 000-0000-0000-00으로 입금",
        &["Account Ask 000-0000-0000-00"],
    );
    is("계좌번호: 00000000000000", &["Account Sure 00000000000000"]);
    is("계좌번호: 3010000000000", &["Account Sure 3010000000000"]);
    // The name of a bank is enough for digits without dashes too.
    is("카카오뱅크 3333000000000", &["Account Ask 3333000000000"]);
    is("3333000000000 (카카오뱅크)", &["Account Ask 3333000000000"]);
    hides("카카오뱅크 3333000000000", &["Account Ask 3333000000000"]);
    is_in_cells(
        "한별\t국민은행\t30200000000013",
        &["Account Ask 30200000000013"],
    );
    // Even when they could begin with a birthday.
    is("농협 3011013000001", &["Account Ask 3011013000001"]);
    is(
        "전화 031-000-1234, 농협 3020000000011",
        &["Phone Sure 031-000-1234", "Account Ask 3020000000011"],
    );
    // The number of a company, and a day.
    is("입금 000-00-00000", &[]);
    is("입금 2026-03-02", &[]);
    is("입금 1000000000원", &[]);
    is("농협 1000000000원", &[]);
    is("1000000000 원을 국민은행에서", &[]);
    // `우리` and `하나` are everyday words.
    is("우리 000-00-0000-000", &[]);
}

#[test]
fn an_account_ends_before_the_next_number() {
    for (behind, number) in [
        (" 2027년 3월 5일까지", "3020000000011"),
        (" 3월 5일까지", "3020000000011"),
        (" 50000원", "3020000000011"),
        (" 1 2 3 4 5", "3020000000011"),
        ("\n2027. 3. 5.", "3020000000011"),
        (" 12,000원", "000-00-0000-000"),
    ] {
        is(
            &format!("입금 계좌: 농협 {number}{behind}"),
            &[&format!("Account Sure {number}")],
        );
    }
    is(
        "계좌: 302 0000 0000 3월 5일",
        &["Account Ask 302 0000 0000"],
    );
    is(
        "계좌: 302 0000 0000 11 2027년",
        &["Account Ask 302 0000 0000 11"],
    );
    // With a dash the same number goes on, and it is too long.
    is("계좌 000-00-0000-000-00", &[]);
    is("계좌 3020000000011-2027", &[]);
}

#[test]
fn a_passport_needs_a_label() {
    is("M00000000", &[]);
    is("여권번호 M00000000", &["Passport Sure M00000000"]);
    is("여권: M000A0000", &["Passport Sure M000A0000"]);
    is("여권 m000a0000", &["Passport Sure m000a0000"]);
    is("여권 AM00000000", &[]);
    is("여권 M000000001", &[]);
    is("여권 B00000000", &[]);
}

#[test]
fn an_address_with_a_flat_is_sure() {
    let whole = "가나시 다라구 마바로 12, 101동 101호";
    is(whole, &[&format!("Address Sure {whole}")]);
    is(
        &format!("집은 {whole}입니다"),
        &[&format!("Address Sure {whole}")],
    );
    is(
        "가나시 다라구 마바로 12",
        &["Address Ask 가나시 다라구 마바로 12"],
    );
    is(
        "주소: 가나시 다라구 마바로 12",
        &["Address Sure 가나시 다라구 마바로 12"],
    );
    is(
        "사아도 가나시 다라면 마바로12번길 3-4",
        &["Address Ask 사아도 가나시 다라면 마바로12번길 3-4"],
    );
    is(
        "가나시 다라구 마바로 12번길 3",
        &["Address Ask 가나시 다라구 마바로 12번길 3"],
    );
    is(
        "가나시 다라구 마바로 지하 12",
        &["Address Ask 가나시 다라구 마바로 지하 12"],
    );
    is(
        "가나시 다라구 마바동 123-4",
        &["Address Ask 가나시 다라구 마바동 123-4"],
    );
    is(
        "가나군 다라면 마바리 123번지",
        &["Address Ask 가나군 다라면 마바리 123번지"],
    );
    // The word behind the number says it without the name of a town.
    is(
        "할머니 댁은 다라면 마바리 123-4번지",
        &["Address Ask 다라면 마바리 123-4번지"],
    );
    is("마바동 123번지에 산다", &["Address Ask 마바동 123번지"]);
    is("마바동 123-4", &[]);
    is("가나군 마바리 1번지", &["Address Ask 가나군 마바리 1번지"]);
    is("마바리 1-2번지", &["Address Ask 마바리 1-2번지"]);
    is(
        "가나시 다라구 마바로 12 (마바동, 가나아파트)",
        &["Address Ask 가나시 다라구 마바로 12 (마바동, 가나아파트)"],
    );
    is(
        "가나시 다라구 마바로 12, 가나아파트 101-1202",
        &["Address Ask 가나시 다라구 마바로 12"],
    );
    is(
        "가나시 다라구 마바로 12, 101-1202",
        &["Address Sure 가나시 다라구 마바로 12, 101-1202"],
    );
    is(
        "가나시 다라구\n마바로 12,\n101동 101호",
        &["Address Sure 가나시 다라구\n마바로 12,\n101동 101호"],
    );
    is(
        "주소: 가나아파트 101동 1202호",
        &["Address Sure 가나아파트 101동 1202호"],
    );
    is(
        "이름\n김하늘\n주소\n가나아파트 101동 1202호",
        &["Address Sure 가나아파트 101동 1202호"],
    );
    is("주소를 적는다.\n교실은 2동 301호", &[]);
}

#[test]
fn a_word_that_ends_like_a_road_is_no_address() {
    for text in [
        "새로 12",
        "앞으로 3명",
        "가나시 앞으로 3명",
        "가나시 다라구 마바로 3명이 갔다",
        "가나시 대표로 12명",
        "차례로 1, 2, 3",
        "가나시 12개 학교",
        "우리 123-4",
        "3층으로 12",
        "운동 12-3",
        "누르면 차례로 12가 나온다",
        "다시 채우므로 6",
        "다시 가나다로 6",
        "입구 바깥쪽으로 12",
        // The best of its kind, and no lot.
        "운동 1번지",
        "맛집 거리 1번지",
    ] {
        is(text, &[]);
    }
}

#[test]
fn the_address_of_a_school_is_folded() {
    is(
        "우 00000 가나시 다라구 마바로 12",
        &["Address Office 가나시 다라구 마바로 12"],
    );
    is(
        "장소: 가나시 다라구 마바로 12",
        &["Address Office 가나시 다라구 마바로 12"],
    );
    is(
        "오시는 길: 가나시 다라구 마바로 12",
        &["Address Office 가나시 다라구 마바로 12"],
    );
}

#[test]
fn a_date_is_a_birth_only_beside_its_word() {
    for date in [
        "2099. 12. 31.",
        "2099-12-31",
        "2099/12/31",
        "2099년 12월 31일",
        "99.12.31.",
        "20991231",
        "991231",
    ] {
        is(date, &[]);
        is(
            &format!("생년월일: {date}"),
            &[&format!("Birth Sure {date}")],
        );
    }
    is("2097. 3. 5.생", &["Birth Sure 2097. 3. 5."]);
    is("2097년 3월 5일생입니다", &["Birth Sure 2097년 3월 5일"]);
    is("생일 2097. 3. 5.", &["Birth Sure 2097. 3. 5."]);
    for text in [
        "하늘이 생일은 2018년 3월 5일이다",
        "생일이 2018년 3월 5일",
        "2018년 3월 5일 출생",
        "2018년 3월 5일에 출생",
        "2018년 3월 5일(출생)",
        "2018년 3월 5일에 태어났다",
        "2018년 3월 5일 태어난 아이",
        "태어난 날은 2018년 3월 5일",
    ] {
        is(text, &["Birth Sure 2018년 3월 5일"]);
        assert!(
            hidden(text).contains(&"Birth Sure 2018년 3월 5일".to_owned()),
            "in: {text}"
        );
    }
    // These words go on, or the day is only where something begins to count.
    is("생일잔치 2018. 3. 5.", &[]);
    is("2018. 3. 5. 출생지", &[]);
    is("2018. 3. 5. 이후 출생", &[]);
    is("2018년 3월 5일 생일에", &[]);
    is("등록일 2099. 12. 31.", &[]);
    is(
        "생년월일: 2097. 3. 5. 등록일: 2099. 3. 2.",
        &["Birth Sure 2097. 3. 5."],
    );
    is("2099년 3월 5일 생일 잔치", &[]);
    is("생일 잔치는 2099. 12. 24.", &[]);
    is("생년월일 2099. 13. 31.", &[]);
}

#[test]
fn a_head_stands_for_its_column() {
    is_in_cells(
        "번호\t이름\t생년월일\t주민등록번호\t계좌번호\t여권번호\n\
         1\t한별\t2097-03-05\t9912313000003\t000-00-0000-000\tM00000000\n\
         2\t이바다\t970306\t9912313000002\t00000000000000\tM000A0000",
        &[
            "Birth Sure 2097-03-05",
            "Resident Sure 9912313000003",
            "Account Sure 000-00-0000-000",
            "Passport Sure M00000000",
            "Birth Sure 970306",
            "Resident Sure 9912313000002",
            "Account Sure 00000000000000",
            "Passport Sure M000A0000",
        ],
    );
    // The name of a bank in the cell beside it does not hide the head.
    is_in_cells(
        "은행\t계좌\n국민\t000-00-0000-000",
        &["Account Sure 000-00-0000-000"],
    );
    // In a text the lines with tabs are rows too.
    is("이름\t전화\n한별\t0310001234", &["Phone Sure 0310001234"]);
}

#[test]
fn an_answer_is_no_head() {
    let of = |text: &str, all: &[&str]| {
        is_in_cells(text, all);
        is(text, all);
        let hidden = hidden(text);
        let missed: Vec<_> = all
            .iter()
            .filter(|one| !hidden.iter().any(|other| other == *one))
            .collect();
        assert!(missed.is_empty(), "{missed:?} go out of: {text}");
    };
    // The name of a bank before the number, and nothing before the next ones.
    of(
        "이름\t계좌번호\n한별\t농협 3020000000012\n이바다\t30200000000013\n최솔\t국민은행 30200000000014",
        &[
            "Account Sure 3020000000012",
            "Account Sure 30200000000013",
            "Account Sure 30200000000014",
        ],
    );
    of(
        "이름\t생년월일\n한별\t2018. 3. 5.(음력)\n이바다\t2018. 11. 30.\n최솔\t180306",
        &[
            "Birth Sure 2018. 3. 5.",
            "Birth Sure 2018. 11. 30.",
            "Birth Sure 180306",
        ],
    );
    of(
        "이름\t주소\n한별\t자택\n이바다\t본인\n최솔\t가나아파트",
        &["Address Sure 가나아파트"],
    );
    // Two such answers in a row are no row of heads.
    of(
        "이름\t주소\t연락처\n한별\t자택\t본인\n이바다\t가나아파트\t1000001234",
        &["Address Sure 가나아파트", "Mobile Sure 1000001234"],
    );
    of(
        "이름\t주소\t연락처\t비고\n한별\t가나아파트\t본인 010-0000-1234\t전화\n이바다\t다라아파트\t1000001235\t",
        &[
            "Address Sure 가나아파트",
            "Mobile Sure 010-0000-1234",
            "Address Sure 다라아파트",
            "Mobile Sure 1000001235",
        ],
    );
    // Below a word that nobody knows here, or below none, an answer says it for the next ones.
    for head in ["이름\t환불\n", "이름\t비고\n", "김하늘\t본인\n", ""] {
        of(
            &format!(
                "{head}한별\t농협 3020000000012\n이바다\t본인\n최솔\t000-00-0000-000\n이수\t30200000000013"
            ),
            &[
                "Account Ask 3020000000012",
                "Account Ask 000-00-0000-000",
                "Account Ask 30200000000013",
            ],
        );
    }
    // An address may be made of such a word and a number.
    of(
        "이름\t주소\n한별\t자택 101-1202",
        &["Address Sure 자택 101-1202"],
    );
}

#[test]
fn an_answer_in_another_piece_is_no_head() {
    let seen = "이름\t계좌번호\t주소\n한별\t농협 3020000000012\t가나아파트";
    let hidden = "\n\n이바다\t농협 3020000000013\t자택\n최솔\t30200000000014\t다라아파트";
    for heads in [[seen, hidden], [hidden, seen]] {
        let layout = Layout::Cells { heads: &heads };
        let of = |text: &str| lines(&finder().find(text, layout, &|| false), text);
        assert_eq!(
            of(hidden),
            [
                "Account Sure 3020000000013",
                "Account Sure 30200000000014",
                "Address Sure 다라아파트",
            ]
        );
        assert_eq!(
            of(seen),
            ["Account Sure 3020000000012", "Address Sure 가나아파트"]
        );
    }
}

#[test]
fn a_second_list_of_a_sheet_has_its_own_heads() {
    is_in_cells(
        "품명\t금액\n사과\t1000001234\n\n이름\t보호자\n한별\t1000001235",
        &["Mobile Sure 1000001235"],
    );
    // One word over one column is enough when it says what the numbers are.
    is_in_cells(
        "품명\t금액\n사과\t1000001234\n\n\t연락처\n\t1000001235",
        &["Mobile Sure 1000001235"],
    );
    is_in_cells(
        "이름\t연락처\n한별\t1000001234\n\n품명\t금액\n사과\t1000001235",
        &["Mobile Sure 1000001234"],
    );
}

#[test]
fn a_birthday_that_became_a_number_is_found() {
    // Without its nought, and as a spreadsheet keeps a day.
    is_in_cells(
        "이름\t생년월일\n한별\t90305\n이바다\t43164",
        &["Birth Sure 90305", "Birth Sure 43164"],
    );
    is_in_cells("이름\t학번\n한별\t90305", &[]);
    is("생년월일 90305", &[]);
}

#[test]
fn a_column_of_days_beside_names_asks() {
    let finder = Finder::new(&roster(), day(2027, 1, 1), CHANGE);
    let of = |text: &str| {
        let layout = Layout::Cells { heads: &[text] };
        lines(&finder.find(text, layout, &|| false), text)
    };
    let rows = [
        "한별\t2018. 3. 5.",
        "이바다\t2018-11-30",
        "최솔\t180306",
        "김민수\t2018.3.7",
        "김하늘\t20180308",
    ];
    assert_eq!(
        of(&rows.join("\n")),
        [
            "Birth Ask 2018. 3. 5.",
            "Birth Ask 2018-11-30",
            "Birth Ask 180306",
            "Birth Ask 2018.3.7",
            "Birth Ask 20180308",
        ]
    );
    // Four are too few, and so are days on which nobody in the class was born.
    assert_eq!(of(&rows[1..].join("\n")).len(), 0);
    assert_eq!(of(&rows.join("\n").replace("18", "26")).len(), 0);
    // Nor when a word over them says something else, even one that nobody knows here.
    let moved = of(&format!("이름\t전입\n{}", rows.join("\n")));
    assert_eq!(moved.len(), 0);
}

#[test]
fn a_head_ends_with_its_table() {
    is(
        "이름\t전화\n한별\t0310001234\n\n다음은 재고표입니다.\n품명\t수량\n사과\t0310001234",
        &["Phone Sure 0310001234", "Phone Bare 0310001234"],
    );
}

#[test]
fn a_head_in_another_piece_counts() {
    let seen = "이름\t연락처\n한별\t01000001234";
    let hidden = "\n\n이바다\t1000001235";
    let heads = [seen, hidden];
    let layout = Layout::Cells { heads: &heads };
    let of = |text: &str| lines(&finder().find(text, layout, &|| false), text);
    assert_eq!(of(hidden), ["Mobile Sure 1000001235"]);
    assert_eq!(of(seen), ["Mobile Sure 01000001234"]);
    // Nothing says so without the other piece.
    is_in_cells(hidden, &[]);
}

#[test]
fn a_phone_that_lost_its_nought_is_found() {
    for head in [
        "연락처",
        "휴대폰",
        "전화",
        "보호자",
        "학생 휴대폰 번호",
        "보호자 연락처(모)",
    ] {
        is_in_cells(
            &format!("이름\t{head}\n한별\t1000001234\n이바다\t10-0000-1234\n최솔\t310001234"),
            &[
                "Mobile Sure 1000001234",
                "Mobile Sure 10-0000-1234",
                "Phone Sure 310001234",
            ],
        );
    }
    is_in_cells("이름\t전화\n한별\t20001234", &["Phone Sure 20001234"]);
    // Without a head the other cells of the column say it, when they are enough.
    is_in_cells(
        "한별\t1000001234\n이바다\t1000001235\n최솔\t1000001236",
        &[
            "Mobile Ask 1000001234",
            "Mobile Ask 1000001235",
            "Mobile Ask 1000001236",
        ],
    );
    is_in_cells("한별\t1000001234\n이바다\t1000001235", &[]);
    is("1000001234", &[]);
}

#[test]
fn a_resident_number_that_lost_its_noughts_is_found() {
    // 2000-01-01, 2000-10-01 and 2009-01-01, which begin with noughts. The sums are wrong, as nobody is to
    // have these numbers, and so each asks. The last one is no number, however many noughts it gets.
    is_in_cells(
        "이름\t주민등록번호\n한별\t1013000000\n이바다\t10013000000\n최솔\t901013000000\n김민수\t13013000000",
        &[
            "Resident Ask 1013000000",
            "Resident Ask 10013000000",
            "Resident Ask 901013000000",
        ],
    );
    is_in_cells("이름\t금액\n한별\t901013000000", &[]);
}

#[test]
fn a_price_of_ten_digits_is_no_phone() {
    is_in_cells(
        "품명\t금액\n가\t1000001234\n나\t1000001235\n다\t1000001236",
        &[],
    );
    // A word that nobody knows here is a head all the same.
    is_in_cells(
        "품명\t들어온 돈\n가\t1000001234\n나\t1000001235\n다\t1000001236",
        &[],
    );
}

#[test]
fn every_cell_under_an_address_head_is_one() {
    is_in_cells(
        "이름\t주소\n한별\t가나시 다라구 마바동 123-4\n이바다\t가나아파트\n최솔\t\n김민수\t마바로 12 101동",
        &[
            "Address Sure 가나시 다라구 마바동 123-4",
            "Address Sure 가나아파트",
            "Address Sure 마바로 12 101동",
        ],
    );
    is_in_cells(
        "이름\t주소\n한별\t가나아파트 (010-0000-1234)",
        &["Address Sure 가나아파트", "Mobile Sure 010-0000-1234"],
    );
    // The schools of a town have addresses that everybody knows, and their teachers have others.
    is_in_cells(
        "학교명\t주소\t전화\n가나초\t가나시 다라로 12\t031-000-1234",
        &[
            "Address Office 가나시 다라로 12",
            "Phone Office 031-000-1234",
        ],
    );
    is_in_cells(
        "학교명\t성명\t주소\t전화\n가나초\t김가나\t가나시 다라로 12\t031-000-1234",
        &["Address Sure 가나시 다라로 12", "Phone Sure 031-000-1234"],
    );
    // Sites and computers have addresses too.
    for head in [
        "사이트 주소",
        "수업 사이트 주소",
        "웹 주소",
        "웹주소(학급)",
        "MAC 주소",
        "교실 PC MAC 주소",
        "링크 주소",
        "접속 주소",
        "서버 주소",
        "URL 주소",
        "블로그 주소",
        "영상 주소",
    ] {
        is_in_cells(
            &format!("번호\t기기명\t{head}\n1\t교사용 노트북\t00:1A:2B:3C:4D:5E"),
            &[],
        );
    }
    for head in ["도로명 주소", "현 주소", "주소(도로명)", "실거주지 주소"] {
        is_in_cells(
            &format!("번호\t성명\t{head}\n1\t한별\t가나아파트"),
            &["Address Sure 가나아파트"],
        );
    }
    // A card of one pupil has its heads to the left.
    is(
        "이름\t한별\n주소\t가나아파트 101-1202\n취미\t책",
        &["Address Sure 가나아파트 101-1202"],
    );
}

#[test]
fn wide_digits_and_dashes_are_read() {
    for number in [
        "９９１２３１－３０００００２",
        "991231–3000002",
        "991231—3000002",
        "991231−3000002",
        "991231‐3000002",
        "991231‑3000002",
        "991231ㅡ3000002",
        "991231ー3000002",
        "991231-\u{200b}3000002",
        "99\u{ad}1231-3000002",
    ] {
        is(number, &[&format!("Resident Sure {number}")]);
    }
    for number in [
        "０１０－００００－１２３４",
        "010–0000–1234",
        "010-\n0000-1234",
        "010-0000-\r\n1234",
        "010\u{a0}0000\u{3000}1234",
        "010\u{2060}-0000-1234",
    ] {
        is(number, &[&format!("Mobile Sure {number}")]);
    }
    is(
        "9 9 1 2 3 1 - 3 0 0 0 0 0 2",
        &["Resident Sure 9 9 1 2 3 1 - 3 0 0 0 0 0 2"],
    );
    is(
        "연락처 0 1 0 0 0 0 0 1 2 3 4",
        &["Mobile Sure 0 1 0 0 0 0 0 1 2 3 4"],
    );
    is("0 1 0 0 0 0 0 1 2 3 4", &[]);
}

#[test]
fn a_number_over_several_cells_is_read() {
    is(
        "주민등록번호\t991231\t3000002",
        &["Resident Sure 991231\t3000002"],
    );
    is("연락처\t010\t0000\t1234", &["Mobile Sure 010\t0000\t1234"]);
    is("991231\t3000003", &[]);
}

#[test]
fn one_number_is_one_hit() {
    // It is a card, and has the groups of an account.
    is(
        "카드 계좌 4111-1111-1111-1111",
        &["Card Sure 4111-1111-1111-1111"],
    );
    is("계좌 010-0000-1234", &["Mobile Sure 010-0000-1234"]);
    is(
        "생년월일 및 주민등록번호 991231-3000002",
        &["Resident Sure 991231-3000002"],
    );
    let text =
        "가나시 다라구 마바로 12, 101동 101호 010-0000-1234 991231-3000002 haneul@example.com";
    assert_eq!(found(text).len(), 4);
}

#[test]
fn what_is_shown_holds_no_whole_value() {
    let who = finder().find("3번 최솔", Layout::Text, &|| false)[0].kind;
    let all = [
        (Kind::Resident, "991231-3000002", "991231-3******"),
        (Kind::Resident, "9912313000002", "991231-3******"),
        (Kind::Resident, "1013000000", "000101-3******"),
        (Kind::Foreigner, "991231-7000005", "991231-7******"),
        (Kind::ResidentMasked, "991231-3******", "99****-3******"),
        (Kind::ResidentMasked, "991231-*******", "99****-*******"),
        (Kind::Passport, "M00000000", "M******00"),
        (Kind::Passport, "M000A0000", "M******00"),
        (Kind::Licence, "11-00-000000-00", "11-**-******-00"),
        (Kind::Mobile, "010-0000-1234", "010-****-1234"),
        (Kind::Mobile, "1000001234", "010-****-1234"),
        (Kind::Mobile, "+82 10-0000-1234", "010-****-1234"),
        (Kind::Phone, "(031)000-1234", "031-***-1234"),
        (Kind::Phone, "02-000-1234", "02-***-1234"),
        (Kind::Email, "haneul@example.com", "h*****@example.com"),
        (Kind::Card, "4111-1111-1111-1111", "4111-****-****-1111"),
        (Kind::Account, "000-00-0000-000", "000*******00"),
        (
            Kind::Address,
            "가나시 다라구 마바로 12, 101동 101호",
            "가나시 다라구 ***",
        ),
        (Kind::Address, "마바로 12", "마***"),
        (Kind::Address, "가나아파트", "가***"),
        (Kind::Birth, "2099. 12. 31.", "2099. **. **."),
        (Kind::Birth, "20991231", "2099****"),
        (Kind::Birth, "991231", "99****"),
        (who, "김하늘", "김*늘"),
        (who, "최솔", "최*"),
        (who, "남궁하늘", "남**늘"),
        (who, "김\n하늘", "김*늘"),
        (Kind::GivenName, "하늘", "하*"),
        (Kind::GivenName, "솔", "*"),
        (Kind::SchoolNumber, "3학년 2반 15번", "*학년 *반 **번"),
        (Kind::SchoolNumber, "15", "**"),
        (Kind::Sensitive, "알레르기", "알***"),
        (Kind::List(3), "", "***"),
    ];
    for (kind, value, shown) in all {
        assert_eq!(masked(kind, value), shown, "{}", name_of(kind));
        assert_ne!(shown, value);
        assert!(shown.contains('*'));
    }
    // Nor of something that is none of it.
    for (kind, _, _) in all {
        for value in [
            "",
            "0",
            "가",
            "1234",
            "가나다 라마바 사",
            "000000000000000000000",
            "김",
        ] {
            let shown = masked(kind, value);
            assert!(shown.contains('*'), "{}", name_of(kind));
            assert_ne!(shown, value);
        }
    }
}

/// Everything at once, among letters of three bytes and some that are in parts.
const ALL: &str = "가정통신문\u{200b} 김하늘이는 3학년 2반 15번, 연락처: ０１０－００００－１２３４, \
     한별과 이바다의 알레르기\n번호\t이름\t주소\n1\t최솔\t가나시 다라구 마바로 12\n\
     계좌 000-00-0000-000 haneul@example.com \u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af} \
     991231-3000002 991231-3****** 김\n하늘 하늘이가 여권 M00000000 4111-1111-1111-1111 🙂";

#[test]
fn places_are_on_whole_letters() {
    let finder = finder();
    let hits = finder.find(ALL, Layout::Text, &|| false);
    let kinds: Vec<String> = hits.iter().map(|hit| name_of(hit.kind)).collect();
    for kind in [
        "Name",
        "Mobile",
        "List(4)",
        "Sensitive",
        "Address",
        "Account",
        "Email",
    ] {
        assert!(kinds.iter().any(|one| one == kind), "{kind} in {kinds:?}");
    }
    in_order(ALL, &hits);
    let hidden: Vec<Hit> = finder.to_hide(ALL).into_iter().map(|one| one.hit).collect();
    in_order(ALL, &hidden);
}

/// Each can be cut out of the text, they come one after the other, and only a list takes no room.
#[track_caller]
fn in_order(text: &str, hits: &[Hit]) {
    let mut end = 0;
    for hit in hits {
        assert!(text.get(hit.at.clone()).is_some());
        assert!(hit.at.start >= end, "one is over another");
        assert_eq!(hit.at.is_empty(), matches!(hit.kind, Kind::List(_)));
        end = hit.at.end;
    }
}

#[test]
fn finding_ends_when_told() {
    let text = "김하늘 010-0000-1234\n".repeat(20_000);
    let asked = Cell::new(0);
    let hits = finder().find(&text, Layout::Text, &|| {
        asked.set(asked.get() + 1);
        asked.get() > 3
    });
    assert_eq!(hits.len(), 0);
    assert_eq!(asked.get(), 4, "it goes on though nobody waits");
    // It asks often enough on all of its ways.
    let all = Cell::new(0);
    let hits = finder().find(&text, Layout::Text, &|| {
        all.set(all.get() + 1);
        false
    });
    assert_eq!(hits.len(), 40_000);
    for stop in 1..=all.get() {
        let asked = Cell::new(0);
        let is_over = || {
            asked.set(asked.get() + 1);
            asked.get() >= stop
        };
        let hits = finder().find(&text, Layout::Text, &is_over);
        assert_eq!(hits.len(), 0);
        assert_eq!(asked.get(), stop);
    }
}

#[test]
fn debug_tells_no_value() {
    let mut roster = roster();
    roster.ours.push("031-000-1234".to_owned());
    let finder = Finder::new(&roster, TODAY, CHANGE);
    let layout = Layout::Cells { heads: &[ALL] };
    let hits = finder.find(ALL, layout, &|| false);
    let hidden = finder.to_hide(ALL);
    assert!(hidden.iter().any(|one| one.back.is_some()));
    let told = format!("{finder:?} {layout:?} {hits:?} {hidden:?} {TODAY:?}");
    for value in ["하늘", "별", "바다", "솔", "1234", "000-", "가나", "haneul"] {
        assert!(!told.contains(value), "{value} in {told}");
    }
    assert!(told.contains("is_back: true"));
}

/// What is hidden, a line each: `GivenName Ask 하늘`, and with what it comes back as: `… -> 김하늘`.
fn hidden(text: &str) -> Vec<String> {
    let all = finder().to_hide(text);
    let line = |one: &ToHide| {
        let hit = &one.hit;
        let mut line = format!(
            "{} {:?} {}",
            name_of(hit.kind),
            hit.grade,
            &text[hit.at.clone()]
        );
        if let Some(back) = &one.back {
            write!(line, " -> {back}").expect("a text takes all");
        }
        line
    };
    all.iter().map(line).collect()
}

#[track_caller]
fn hides(text: &str, all: &[&str]) {
    assert_eq!(hidden(text), all, "in: {text}");
}

#[test]
fn a_given_name_with_a_particle_is_to_hide() {
    for (text, given) in [
        ("하늘이가 왔다", "하늘"),
        ("하늘아 안녕", "하늘"),
        ("민수는 잘한다", "민수"),
        ("오늘은 하늘이", "하늘"),
        ("솔아", "솔"),
        ("솔이가 왔다", "솔"),
        ("그때 별이는", "별"),
        // These are words as well, which is what it costs.
        ("하늘이 맑다", "하늘"),
        ("바다의 날", "바다"),
        ("(하늘)", "하늘"),
        ("하늘, 민수는 오지 않음", "하늘"),
    ] {
        let all = hidden(text);
        assert_eq!(
            all.first(),
            Some(&format!("GivenName Ask {given}")),
            "in: {text}"
        );
    }
    hides(
        "하늘이와 민수",
        &["GivenName Ask 하늘", "GivenName Ask 민수"],
    );
    // Of four syllables two may be the family name.
    hides("궁하늘이가", &["GivenName Ask 궁하늘"]);
}

#[test]
fn a_given_name_is_known_however_the_list_writes_the_whole_one() {
    let pupils = [
        "김하늘A",
        "김하늘B",
        "이 바다솔",
        "한노을2",
        "존 스미스",
        "Ann Lee",
    ];
    let pupils = (1..).zip(pupils).map(|(number, name)| NewPupil {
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
    // Another name that a teacher gave is no family name with a given one.
    roster.classes[0].pupils[0].also.push("솜이".to_owned());
    let finder = Finder::new(&roster, TODAY, CHANGE);
    for (text, given) in [
        ("하늘이가 또 울었다", "하늘"),
        ("하늘아 안녕", "하늘"),
        ("바다솔은 왔다", "바다솔"),
        ("노을이와 놀았다", "노을"),
        ("스미스는 왔다", "스미스"),
    ] {
        let all = finder.to_hide(text);
        let all: Vec<_> = all
            .iter()
            .map(|one| (one.hit.kind, &text[one.hit.at.clone()]))
            .collect();
        assert_eq!(all, [(Kind::GivenName, given)], "in: {text}");
    }
    for text in ["이야기", "이야, 좋다", "이아"] {
        assert_eq!(finder.to_hide(text).len(), 0, "in: {text}");
    }
}

#[test]
fn a_word_that_begins_like_one_is_not() {
    for text in [
        "하늘색",
        "하늘누리",
        "학생 수가 많다",
        "이하늘",
        "솔직히",
        "솔",
        "솔은 바늘이 둘이다",
        "별도로",
        "바다색 종이",
        "수가 많다",
        "푸른하늘이",
    ] {
        hides(text, &[]);
    }
}

#[test]
fn a_name_over_a_line_end_is_to_hide() {
    hides("오늘 김하\n늘이 왔다", &["Name Sure 김하\n늘 -> 김하늘"]);
    hides(
        "오늘 김\r\n하늘은 왔다",
        &["Name Sure 김\r\n하늘 -> 김하늘"],
    );
    hides("오늘 남궁\n하늘", &["Name Sure 남궁\n하늘 -> 남궁하늘"]);
    // Two lines may end in a part of it, and two letters are found anywhere.
    hides("오늘 김\n하\n늘이", &["Name Ask 김\n하\n늘 -> 김 하 늘"]);
    hides("과정 이\n수", &["Name Ask 이\n수 -> 이 수"]);
    // Over an empty line it is none.
    hides("오늘 김\n\n하늘색", &[]);
}

#[test]
fn a_spaced_name_in_a_sentence_is_to_hide() {
    hides(
        "김 하늘, 이 바다, 최 솔",
        &["Name Ask 김 하늘", "Name Ask 이 바다", "Name Ask 최 솔"],
    );
    hides("오늘 김 하늘이 왔다", &["Name Ask 김 하늘"]);
    hides("오늘 김 하 늘이 왔다", &["Name Ask 김 하 늘"]);
    hides("학급의 이 수를 세어", &["Name Ask 이 수"]);
    // Something goes on before it: `사람이 수를`.
    hides("사람이 수를 센다", &[]);
    hides("이름: 김 하늘, 반: 2", &["Name Sure 김 하늘 -> 김하늘"]);
    hides("성명 최   솔", &["Name Sure 최   솔 -> 최솔"]);
    hides("김 하 늘", &["Name Sure 김 하 늘 -> 김하늘"]);
    hides(
        "1\t이  수",
        &["SchoolNumber Sure 1", "Name Sure 이  수 -> 이수"],
    );
}

#[test]
fn a_name_with_signs_in_it_is_to_hide() {
    // Marks that only say how a word looks change nothing of what it is.
    hides("김**하**늘이", &["Name Sure 김**하**늘"]);
    hides("김하**늘**색", &["Name Ask 김하**늘"]);
    hides("최**솔**은", &["Name Ask 최**솔"]);
    hides(
        "3번 최**솔**은",
        &["SchoolNumber Sure 3번", "Name Sure 최**솔"],
    );
    // Others part things too.
    hides("김-하-늘", &["Name Ask 김-하-늘"]);
    hides("이 · 바 · 다", &["Name Ask 이 · 바 · 다"]);
    hides("| 남궁 | 하늘 |", &["Name Ask 남궁 | 하늘"]);
    hides("하**늘**이가", &["GivenName Ask 하**늘"]);
    for text in [
        "이. 수업은",
        "이 - 바다색",
        "좋아하**늘**색",
        "김*****하늘색",
        "- 이\n- 수",
        "3.15",
    ] {
        hides(text, &[]);
    }
    // It is for who hides, and no finding for the person.
    for text in ["김**하**늘이", "이-바-다"] {
        assert_eq!(finder().find(text, Layout::Text, &|| false), []);
    }
}

#[test]
fn a_whole_name_wins_over_one_in_parts() {
    // `이 수` begins before the name that is there for sure.
    let mut roster = roster();
    let class = Draft {
        name: "3-3".to_owned(),
        grade: Some(3),
        room: Some(3),
        pupils: vec![NewPupil {
            number: Some(1),
            name: "수민아".to_owned(),
            note: String::new(),
            left: false,
        }],
    };
    roster.add(class).expect("room for a class");
    let finder = Finder::new(&roster, TODAY, CHANGE);
    let text = "그리고 이 수민아는 왔다";
    let all = finder.to_hide(text);
    assert_eq!(all.len(), 1);
    assert_eq!(&text[all[0].hit.at.clone()], "수민아");
    assert_eq!(all[0].hit.grade, Grade::Sure);
}

#[test]
fn a_name_in_two_cells_is_to_hide() {
    hides("김\t하늘\t축구", &["Name Sure 김\t하늘 -> 김하늘"]);
    hides(
        "성\t이름\n남궁\t하늘\n최\t솔",
        &[
            "Name Sure 남궁\t하늘 -> 남궁하늘",
            "Name Sure 최\t솔 -> 최솔",
        ],
    );
    // Only when both are all that is in them.
    hides("김\t하늘색", &[]);
}

#[test]
fn letters_nobody_sees_do_not_hide_a_name_from_us() {
    for unseen in [
        '\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}', '\u{ad}',
    ] {
        let name = format!("김{unseen}하{unseen}늘");
        hides(
            &format!("오늘 {name}은"),
            &[&format!("Name Sure {name} -> 김하늘")],
        );
        let given = format!("하{unseen}늘");
        hides(
            &format!("{given}이가"),
            &[&format!("GivenName Ask {given}")],
        );
    }
}

#[test]
fn a_number_beside_a_name_is_to_hide_too() {
    hides("⑮ 김하늘", &["SchoolNumber Sure ⑮", "Name Sure 김하늘"]);
    // The word of the number has gone to the next cell.
    hides("82\t번김하늘", &["Name Sure 김하늘"]);
    hides(
        "15,김하늘,축구",
        &["SchoolNumber Sure 15", "Name Sure 김하늘"],
    );
    hides(
        "\"15\",\"김하늘\"",
        &["SchoolNumber Sure 15", "Name Sure 김하늘"],
    );
    hides(
        "15번 김하늘",
        &["SchoolNumber Sure 15번", "Name Sure 김하늘"],
    );
    hides("15 김하늘", &["SchoolNumber Sure 15", "Name Sure 김하늘"]);
    hides("15.김하늘", &["SchoolNumber Sure 15", "Name Sure 김하늘"]);
    hides("15김하늘", &["SchoolNumber Sure 15", "Name Sure 김하늘"]);
    hides(
        "3학년 2반 15번 김하늘",
        &["SchoolNumber Sure 3학년 2반 15번", "Name Sure 김하늘"],
    );
    hides(
        "3-2-15 김하늘",
        &["SchoolNumber Sure 3-2-15", "Name Sure 김하늘"],
    );
    hides(
        "김하늘 15번",
        &["Name Sure 김하늘", "SchoolNumber Sure 15번"],
    );
    hides(
        "김하늘(3학년 2반 15번)은",
        &["Name Sure 김하늘", "SchoolNumber Sure 3학년 2반 15번"],
    );
    hides(
        "15\t김하늘\t축구",
        &["SchoolNumber Sure 15", "Name Sure 김하늘"],
    );
    hides(
        "김하늘\t축구\t15번",
        &["Name Sure 김하늘", "SchoolNumber Sure 15번"],
    );
    hides(
        "번호\t특기\t이름\n15\t축구\t김하늘",
        &["SchoolNumber Sure 15", "Name Sure 김하늘"],
    );
    hides(
        "학번\t특기\t이름\n30299\t축구\t김하늘",
        &["SchoolNumber Sure 30299", "Name Sure 김하늘"],
    );
    hides(
        "15번 하늘이",
        &["SchoolNumber Sure 15번", "GivenName Ask 하늘"],
    );
}

#[test]
fn a_year_or_a_page_number_stays() {
    for text in [
        "2027 김하늘",
        "12쪽 김하늘",
        "10분 김하늘",
        "3.15 김하늘",
        "김하늘 95점",
        "김하늘 3번째",
        "이름\t점수\n김하늘\t95",
        "점수\t이름\n95\t김하늘",
    ] {
        hides(text, &["Name Sure 김하늘"]);
    }
}

#[test]
fn the_last_cell_of_a_row_is_no_number_of_the_next_pupil() {
    for text in [
        "이름\t국어\n김하늘\t95\n이바다\t80\n김민수\t70",
        "김하늘\t95\n이바다\t80\n김민수\t70",
        "김하늘\t95\n\t이바다\t80\n김민수\t70",
        "김하늘\t⑤\n이바다\t④\n김민수\t③",
        "김하늘\t95\n이바다\n김민수\t70",
    ] {
        hides(
            text,
            &["Name Sure 김하늘", "Name Sure 이바다", "Name Sure 김민수"],
        );
    }
    // Nor does it make a name of a word: the eleventh is called so.
    let text = "김하늘\t11\n이수 과목\t80";
    hides(text, &["Name Sure 김하늘", "Name Ask 이수"]);
    // A form that was read has each of its cells in a line.
    hides(
        "15\n김하늘\n2\n이바다",
        &[
            "SchoolNumber Sure 15",
            "Name Sure 김하늘",
            "SchoolNumber Sure 2",
            "Name Sure 이바다",
        ],
    );
}

#[test]
fn a_school_number_that_fits_is_to_hide_anywhere() {
    hides("학번은 30215입니다", &["SchoolNumber Sure 30215"]);
    hides("30299명", &[]);
    hides("3학년 2반 15번 학생", &["SchoolNumber Sure 3학년 2반 15번"]);
    hides("3학년 2반 29번 학생", &[]);
    hides("제3-2-15호", &[]);
    hides("1302150", &[]);
}

#[test]
fn bare_numbers_are_to_hide_as_they_are() {
    hides("8801062000000", &["Resident Bare 8801062000000"]);
    hides("교무실 031)000-1234", &["Phone Office 031)000-1234"]);
    // Neither an account nor a phone, but it goes out of no text for that.
    for text in [
        "전화 농협 9912313000003",
        "비고\t연락처\n국민은행 000-00-0000-000\t9912313000003",
    ] {
        let hidden = hidden(text);
        assert!(
            hidden.contains(&"Resident Bare 9912313000003".to_owned()),
            "{hidden:?} in: {text}"
        );
    }
}

#[test]
fn find_gives_none_of_these() {
    for text in [
        "하늘이가 왔다",
        "솔아",
        "30215",
        "3학년 2반 15번 학생",
        "오늘 김 하늘이 왔다",
        "김\t하늘",
    ] {
        assert_eq!(
            finder().find(text, Layout::Text, &|| false),
            [],
            "in: {text}"
        );
    }
    let text = "15번 김하늘";
    assert_eq!(finder().find(text, Layout::Text, &|| false).len(), 1);
    // And what is hidden has no word about health and no list in it.
    let text = "한별, 이바다, 최솔: 알레르기";
    assert_eq!(finder().find(text, Layout::Text, &|| false).len(), 5);
    assert_eq!(finder().to_hide(text).len(), 3);
}

/// `text` with a sign in place of each thing that is to hide.
fn without(text: &str, hidden: &[ToHide]) -> String {
    let mut left = String::new();
    let mut at = 0;
    for one in hidden {
        left.push_str(&text[at..one.hit.at.start]);
        left.push('#');
        at = one.hit.at.end;
    }
    left + &text[at..]
}

/// A name in one of its writings and what follows it, never with a letter before it.
fn written_name() -> impl Strategy<Value = String> {
    let names = prop::sample::select(vec![
        "김하늘",
        "이바다",
        "최솔",
        "이수",
        "남궁하늘",
        "김민수",
        "하늘",
        "바다",
        "민수",
    ]);
    let between =
        prop::sample::select(vec!["", "", "", " ", "  ", "\n", "\r\n", "\u{200b}", " \n"]);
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
        "색 ",
    ]);
    let front = prop::sample::select(vec![
        "",
        "",
        "15",
        "15번 ",
        "번호 15. ",
        "- ",
        "학생 ",
        "이름: ",
        "\t",
    ]);
    (front, names, between, 1..3_usize, behind).prop_map(|(front, name, between, cut, behind)| {
        let letters: Vec<char> = name.chars().collect();
        // A name without its family name is only known in one piece.
        let is_whole = !["하늘", "바다", "민수"].contains(&name);
        let cut = cut.min(letters.len() - 1);
        let (one, other) = letters.split_at(cut);
        let between = if is_whole { between } else { "" };
        let (one, other): (String, String) = (one.iter().collect(), other.iter().collect());
        format!("{front}{one}{between}{other}{behind}")
    })
}

/// Words of the kind that documents are made of, and pieces that look like something.
fn piece() -> impl Strategy<Value = String> {
    let fixed = prop::sample::select(vec![
        "김하늘",
        "이바다",
        "최솔",
        "이수",
        "김",
        "하늘",
        "솔",
        "이가",
        "는",
        "번",
        "학생",
        "이름",
        "반",
        "학년",
        "전화",
        "계좌",
        "주소",
        "생년월일",
        "여권",
        "카드",
        "가나시",
        "다라구",
        "마바로",
        "동",
        "호",
        "알레르기",
        "교무실",
        "우",
        " ",
        " ",
        "\t",
        "\n",
        "\r\n",
        "\n\n",
        "-",
        "-",
        ".",
        "(",
        ")",
        "~",
        "@",
        "+82",
        "010",
        "0000",
        "1234",
        "991231",
        "3000002",
        "4111",
        "M",
        "15",
        "3",
        "*",
        "ㅡ",
        "\u{200b}",
        "\u{1112}\u{1161}",
        "\u{11ab}",
        "🙂",
        "example",
        ".com",
        "０",
        "９",
        "x",
        ",",
        "/",
    ]);
    prop_oneof![
        8 => fixed.prop_map(str::to_owned),
        1 => "[0-9]{1,16}",
        1 => any::<char>().prop_map(|c| c.to_string()),
    ]
}

fn text() -> impl Strategy<Value = String> {
    prop::collection::vec(piece(), 0..60).prop_map(|pieces| pieces.concat())
}

/// Something between two groups of a number that says nothing.
fn between() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "-",
        " - ",
        "–",
        "－",
        "-\u{200b}",
        "\u{2060}-",
        "-\n",
        "ㅡ",
        " -",
        "- ",
    ])
    .prop_map(str::to_owned)
}

/// A word that may stand on either side of a number without being a part of it.
fn beside() -> impl Strategy<Value = String> {
    prop::sample::select(vec!["", " ", "가", "(", "\n", "번호: ", "😀", ",", "를 "])
        .prop_map(str::to_owned)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    /// Whatever a text is made of, each place can be cut out of it and none is over another.
    #[test]
    fn any_text_is_looked_through(text in text()) {
        let finder = finder();
        in_order(&text, &finder.find(&text, Layout::Text, &|| false));
        in_order(&text, &finder.find(&text, Layout::Cells { heads: &[&text] }, &|| false));
        let hidden: Vec<Hit> = finder.to_hide(&text).into_iter().map(|one| one.hit).collect();
        in_order(&text, &hidden);
        for at in finder.sensitive(&text) {
            prop_assert!(text.get(at).is_some_and(|word| !word.is_empty()));
        }
    }

    /// A phone is found however its groups are parted and whatever stands beside it.
    #[test]
    fn a_phone_is_found_in_any_writing(
        front in beside(), one in between(), other in between(), back in beside(), last in 1000..9999_u16,
    ) {
        let number = format!("010{one}0000{other}{last}");
        let text = format!("{front}{number}{back}");
        let hits = finder().find(&text, Layout::Text, &|| false);
        prop_assert!(hits.iter().any(|hit| hit.kind == Kind::Mobile && text[hit.at.clone()] == number));
    }

    /// The same for the number of a person, whose first digits may be any day.
    #[test]
    fn a_resident_number_is_found_in_any_writing(
        front in beside(), one in between(), back in beside(),
        year in 0..99_u8, month in 1..=12_u8, of_month in 1..=28_u8, last in 0..999_999_u32,
    ) {
        let number = format!("{year:02}{month:02}{of_month:02}{one}3{last:06}");
        let text = format!("{front}{number}{back}");
        let hits = finder().find(&text, Layout::Text, &|| false);
        prop_assert!(hits.iter().any(|hit| hit.kind == Kind::Resident && text[hit.at.clone()] == number));
    }

    /// Nor is one left that was spread out or cut, when what nobody sees goes too. Only a name that has other
    /// letters before it is left alone: `사람이 수를`.
    #[test]
    fn no_name_in_parts_is_left(pieces in prop::collection::vec(written_name(), 1..12)) {
        let text = pieces.concat();
        let left = without(&text, &finder().to_hide(&text));
        let left: String = left.chars().filter(|c| !c.is_whitespace() && *c != '\u{200b}').collect();
        for name in ["김하늘", "이바다", "최솔", "이수", "남궁하늘", "김민수"] {
            prop_assert!(!left.contains(name), "a name is left");
        }
        let words: Vec<&str> = left.split(|c: char| !('가'..='힣').contains(&c)).collect();
        for given in ["하늘이가", "하늘은", "바다는", "솔이가", "솔아", "민수와"] {
            prop_assert!(!words.contains(&given), "a given name is left");
        }
    }

    /// No name of the lists is left when what is to hide is taken out, in whatever way it was cut.
    #[test]
    fn no_whole_name_is_left(text in text()) {
        // Letters in parts may make another one of the last of a name: `이바단`.
        let text: String = text.nfc().collect();
        let left = without(&text, &finder().to_hide(&text));
        for name in ["김하늘", "이바다", "최솔", "이수"] {
            prop_assert!(!left.contains(name), "a name is left");
        }
    }
}

/// Texts that are made to take long: each of them would be tried from every letter.
#[test]
fn a_text_made_to_take_long_is_looked_through() {
    for (piece, count) in [
        ("1 ", 25_000),
        ("010-", 12_000),
        ("0", 50_000),
        ("김 ", 25_000),
        ("김\n", 25_000),
        ("이 수 ", 12_000),
        ("a@", 25_000),
        ("a@a.", 12_000),
        ("가나시 ", 12_000),
        ("로 1 ", 12_000),
        ("1동 ", 12_000),
        ("계좌 ", 12_000),
        ("계좌 000-00-0000-000-", 5_000),
        ("991231-3*", 6_000),
        ("\t", 50_000),
        ("김\t", 25_000),
        ("1\t", 25_000),
        ("이름\t전화\n", 7_000),
        ("(", 50_000),
        ("\u{1112}\u{1161}", 25_000),
        ("\u{1161}", 50_000),
        ("\u{200b}", 50_000),
        ("알레르기 ", 10_000),
        ("김하늘", 12_000),
        ("김하늘\t", 12_000),
        ("15번", 18_000),
        ("3-2-", 18_000),
    ] {
        let text = piece.repeat(count);
        let finder = finder();
        in_order(&text, &finder.find(&text, Layout::Text, &|| false));
        in_order(
            &text,
            &finder.find(&text, Layout::Cells { heads: &[&text] }, &|| false),
        );
        finder.to_hide(&text);
        finder.sensitive(&text);
    }
}

#[test]
fn a_who_is_the_pupil_with_the_number_beside_the_name() {
    let mut roster = roster();
    let class = Draft {
        name: "3-3".to_owned(),
        grade: Some(3),
        room: Some(3),
        pupils: vec![NewPupil {
            number: Some(21),
            name: "김하늘".to_owned(),
            note: String::new(),
            left: false,
        }],
    };
    let other = roster.add(class).expect("room for a class");
    let finder = Finder::new(&roster, TODAY, CHANGE);
    let who = |text: &str| -> Who {
        let hits = finder.find(text, Layout::Text, &|| false);
        match hits.first().map(|hit| hit.kind) {
            Some(Kind::Name(who)) => who,
            _ => panic!("no name"),
        }
    };
    assert_ne!(who("15번 김하늘").class, other);
    assert_eq!(who("21번 김하늘").class, other);
    assert_eq!(who("김하늘(21번)").class, other);
}

/// The time for a million letters: a year of letters to parents in one text, with four hundred pupils.
/// `cargo test --release -p rf-roster --test personal -- --ignored --nocapture`.
#[test]
#[ignore = "measures, and decides nothing"]
fn a_million_letters() {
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
    let mut roster = Roster::default();
    for (room, names) in (1..).zip(names.chunks(25)) {
        let pupils = (1..).zip(names).map(|(number, name)| NewPupil {
            number: Some(number),
            name: name.clone(),
            note: String::new(),
            left: false,
        });
        let class = Draft {
            name: format!("3-{room}"),
            grade: Some(3),
            room: Some(room),
            pupils: pupils.collect(),
        };
        roster.add(class).expect("room for a class");
    }
    let begun = Instant::now();
    let finder = Finder::new(&roster, TODAY, CHANGE);
    println!(
        "the finder for {} pupils: {:?}",
        names.len(),
        begun.elapsed()
    );
    let letter = "가정통신문 제2027-12호. 학부모님 안녕하십니까? 학생들의 건강한 생활을 위하여 2027년 3월 5일(금) \
         오후 2시부터 강당에서 설명회를 엽니다. 문의는 교무실(031-000-1234)로 해 주시기 바랍니다. \
         참가비는 1인당 12,000원이며 앞으로 3회에 걸쳐 나누어 걷습니다.\n";
    let list = "15\t김하늘\t010-0000-1234\t가나시 다라구 마바로 12\n";
    let mut text = String::new();
    while text.chars().count() < 1_000_000 {
        for _ in 0..40 {
            text.push_str(letter);
        }
        text.push_str("번호\t이름\t연락처\t주소\n");
        text.push_str(&list.repeat(25));
    }
    for (what, text) in [
        ("letters to parents", &text),
        ("rows of a list", &list.repeat(23_000)),
    ] {
        let letters = text.chars().count();
        let begun = Instant::now();
        let hits = finder.find(text, Layout::Text, &|| false);
        println!(
            "{what}: {letters} letters, {} hits: {:?}",
            hits.len(),
            begun.elapsed()
        );
        let begun = Instant::now();
        let hits = finder.to_hide(text);
        println!("  to hide: {} hits: {:?}", hits.len(), begun.elapsed());
        let begun = Instant::now();
        let other = format!("{text}\n");
        let sheet = Layout::Cells {
            heads: &[text, &other],
        };
        let hits = finder.find(text, sheet, &|| false);
        println!(
            "  as a sheet of two pieces: {} hits: {:?}",
            hits.len(),
            begun.elapsed()
        );
    }
}
