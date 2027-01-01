//! The names, the classes, the file they are kept in, and that none of it tells a name where it should
//! not. All names are invented.

use proptest::prelude::*;
use rf_roster::file::{NoRoster, from_text, to_text};
use rf_roster::paste::{Draft, NewPupil, read};
use rf_roster::{
    Class, ClassId, MOST_CLASSES, MOST_PUPILS, Pupil, PupilId, Roster, TooMany, Who, key, shown,
};

fn draft(name: &str, pupils: &[(u16, &str)]) -> Draft {
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        number: Some(*number),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    Draft {
        name: name.to_owned(),
        grade: Some(3),
        room: Some(2),
        pupils: pupils.collect(),
    }
}

fn roster() -> (Roster, ClassId) {
    let mut roster = Roster::default();
    let id = roster
        .add(draft(
            "2027 3학년 2반",
            &[(1, "김하늘"), (2, "이바다"), (4, "최솔")],
        ))
        .expect("room for a class");
    roster.ours.push("031-000-1234".to_owned());
    (roster, id)
}

fn class(roster: &Roster, id: ClassId) -> &Class {
    let found = roster.classes.iter().find(|class| class.id == id);
    found.expect("the class")
}

fn pupil<'a>(roster: &'a Roster, id: ClassId, name: &str) -> &'a Pupil {
    let mut pupils = class(roster, id).pupils.iter();
    let found = pupils.find(|pupil| pupil.name == name);
    found.expect("the pupil")
}

#[test]
fn split_letters_and_spaces_make_no_other_name() {
    for other in [
        "\u{1100}\u{1175}\u{11b7}\u{1112}\u{1161}\u{1102}\u{1173}\u{11af}",
        "김 하늘",
        "김\u{3000}하늘",
        "김\u{a0}하\u{2003}늘 ",
        "김\u{200b}하늘",
        "\u{feff}김하늘\u{200d}",
        "김\u{ad}하\u{2060}늘",
        // Letters are joined across what nobody sees.
        "\u{1100}\u{200b}\u{1175}\u{11b7}하늘",
        "김\r\n하늘",
    ] {
        assert_eq!(key(other), "김하늘", "{}", other.escape_unicode());
        assert_eq!(shown(other), "김하늘", "{}", other.escape_unicode());
    }
    assert_eq!(key("１５　김하늘Ａ"), "15김하늘a");
    assert_eq!(key("KIM Haneul"), "kimhaneul");
    assert_ne!(key("김하늘"), key("김하눌"));
    assert_eq!(key(" \u{200b}\t"), "");
}

#[test]
fn a_name_from_abroad_keeps_its_space() {
    for name in [
        "하늘 존 스미스",
        "응우옌 티 하늘",
        "NGUYEN THI HANEUL",
        "Smith 하늘",
        "하늘 스미스",
        "O'Neill Jane-Mary",
        "Nguyễn Văn An",
    ] {
        assert_eq!(shown(name), name);
        let spread = name.replace(' ', " \u{3000} ");
        assert_eq!(shown(&spread), name);
        assert_eq!(key(&spread), key(name));
        // And it gets through a paste as it is.
        let table = read(&format!("1\t김하늘\n2\t{spread}\n3\t이바다\n")).expect("a table");
        let drafts = table.drafts();
        assert_eq!(drafts.classes[0].pupils[1].name, name);
    }
    for (spread, name) in [
        ("이   솔", "이솔"),
        ("남 궁 하 늘", "남궁하늘"),
        ("남궁 하늘", "남궁하늘"),
        ("남궁 솔", "남궁솔"),
        ("  최솔 ", "최솔"),
    ] {
        assert_eq!(shown(spread), name);
    }
}

#[test]
fn a_mark_that_tells_two_of_one_name_apart_is_not_the_name() {
    let mut roster = Roster::default();
    let id = roster
        .add(draft(
            "",
            &[(1, "김하늘A"), (2, "김하늘 B"), (3, "이바다2"), (4, "최솔")],
        ))
        .expect("room for a class");
    let also = class(&roster, id).pupils.iter();
    let also: Vec<_> = also
        .map(|pupil| (pupil.name.as_str(), pupil.also.clone()))
        .collect();
    assert_eq!(
        also,
        [
            ("김하늘A", vec!["김하늘".to_owned()]),
            ("김하늘 B", vec!["김하늘".to_owned()]),
            ("이바다2", vec!["이바다".to_owned()]),
            ("최솔", Vec::new())
        ]
    );
}

#[test]
fn a_roster_reads_back() {
    let (mut roster, id) = roster();
    let pupils = &mut roster.classes[0].pupils;
    pupils[0].also.push("하늘 \"킴\"".to_owned());
    pupils[1].left = true;
    pupils[1].note = "전출\n(5.12.)".to_owned();
    pupils[2].number = None;
    roster.add(Draft::default()).expect("room for a class");
    let text = to_text(&roster);
    let back = from_text(&text).expect("a roster");
    assert!(back == roster, "the roster is another one");
    assert_eq!(pupil(&back, id, "김하늘").also, ["하늘 \"킴\""]);
    assert_eq!(to_text(&back), text);
    let empty = from_text(&to_text(&Roster::default())).expect("an empty roster");
    assert_eq!(empty, Roster::default());
}

#[test]
fn a_file_a_person_has_touched_is_read() {
    // Saved by an editor that puts a mark at the start, with what has a default left out.
    let text = "\u{feff}{\"version\":1,\"classes\":[{\"id\":4,\"name\":\"가\",\"pupils\":[\
                {\"id\":9,\"name\":\"이바다\",\"number\":7},{\"id\":8,\"name\":\"김하늘\",\"number\":3}]}]}\r\n";
    let mut roster = from_text(text).expect("a roster");
    let names: Vec<_> = roster.classes[0]
        .pupils
        .iter()
        .map(|pupil| &pupil.name)
        .collect();
    assert_eq!(names, ["김하늘", "이바다"]);
    // No id that is in it is given again.
    let id = roster.add(draft("나", &[(1, "최솔")])).expect("room");
    assert!(id.0 > 9 && roster.classes[1].pupils[0].id.0 > 9);
}

#[test]
fn a_newer_file_is_not_read() {
    for text in [
        "{\"version\":2,\"classes\":[],\"ours\":[]}",
        "{\"version\":2}",
        "{\"classes\":{\"by\":\"another way\"},\"version\":900}",
    ] {
        assert_eq!(from_text(text).err(), Some(NoRoster::Newer), "{text}");
    }
}

#[test]
fn what_a_newer_app_added_is_written_back() {
    let text = "{\"version\":1,\"next\":12,\"seats\":[1,2],\"ours\":[],\"classes\":[{\"id\":4,\"name\":\"가\",\
                \"colour\":\"sky\",\"pupils\":[{\"id\":9,\"name\":\"이바다\",\"number\":7,\"seat\":{\"row\":3}},\
                {\"id\":10,\"name\":\"최솔\",\"number\":8,\"seat\":{\"row\":4}}]}]}";
    let mut roster = from_text(text).expect("a roster");
    roster
        .replace(ClassId(4), draft("가", &[(1, "김하늘"), (7, "이바다")]))
        .expect("room");
    let back = to_text(&roster);
    for kept in [
        "\"seats\":[1,2]",
        "\"colour\":\"sky\"",
        "\"seat\":{\"row\":3}",
    ] {
        assert!(back.contains(kept), "{kept}");
    }
    // What was said of one who is gone goes too.
    assert!(!back.contains("\"row\":4"));
    assert!(roster.remove(ClassId(4)));
    assert!(!to_text(&roster).contains("sky"));
}

#[test]
fn a_cut_file_is_broken() {
    let (roster, _) = roster();
    let text = to_text(&roster);
    let text = text.trim_end();
    for end in (0..text.len()).filter(|end| text.is_char_boundary(*end)) {
        assert_eq!(
            from_text(&text[..end]).err(),
            Some(NoRoster::Broken),
            "{end}"
        );
    }
    for text in [
        "\0\0\0\0",
        "null",
        "[]",
        "{}",
        "{\"version\":0,\"classes\":[]}",
        "{\"version\":1}",
        "{\"version\":\"1\",\"classes\":[]}",
        "{\"version\":1,\"classes\":[{\"id\":1,\"name\":\"가\",\"pupils\":[{\"id\":1,\"name\":7}]}]}",
        // Two of one id: nobody could say who is meant.
        "{\"version\":1,\"classes\":[{\"id\":1,\"name\":\"가\",\"pupils\":[]},{\"id\":1,\"name\":\"나\",\"pupils\":[]}]}",
        "{\"version\":1,\"classes\":[{\"id\":1,\"name\":\"가\",\"pupils\":[{\"id\":2,\"name\":\"최솔\"},{\"id\":2,\"name\":\"한별\"}]}]}",
        // No id could be given after it.
        "{\"version\":1,\"classes\":[{\"id\":4294967295,\"name\":\"가\",\"pupils\":[]}]}",
    ] {
        assert_eq!(from_text(text).err(), Some(NoRoster::Broken), "{text}");
    }
    let deep = format!(
        "{{\"version\":1,\"classes\":[],\"x\":{}",
        "[".repeat(200_000)
    );
    assert_eq!(from_text(&deep).err(), Some(NoRoster::Broken));
}

#[test]
fn a_class_replaced_keeps_ids_and_other_names() {
    let (mut roster, id) = roster();
    roster.classes[0].pupils[0].also.push("Haneul".to_owned());
    let old: Vec<PupilId> = class(&roster, id)
        .pupils
        .iter()
        .map(|pupil| pupil.id)
        .collect();
    roster
        .replace(id, draft("", &[(1, "한별"), (2, "김 하늘"), (4, "최솔")]))
        .expect("room");
    let now = pupil(&roster, id, "김하늘");
    assert_eq!((now.id, now.number), (old[0], Some(2)));
    assert_eq!(now.also, ["Haneul"]);
    assert_eq!(pupil(&roster, id, "최솔").id, old[2]);
    assert!(!old.contains(&pupil(&roster, id, "한별").id));
    assert_eq!(class(&roster, id).pupils.len(), 3);
    // A table that does not say its name takes none away.
    assert_eq!(class(&roster, id).name, "2027 3학년 2반");
    assert_eq!(roster.classes.len(), 1);
}

#[test]
fn two_of_one_name_are_told_apart_by_their_numbers() {
    let mut roster = Roster::default();
    let id = roster
        .add(draft("", &[(3, "김하늘"), (9, "김하늘")]))
        .expect("room");
    roster.classes[0].pupils[0].also.push("셋째".to_owned());
    roster.classes[0].pupils[1].also.push("아홉째".to_owned());
    // One of them has another number now, and the other comes first in the table.
    roster
        .replace(
            id,
            draft("", &[(9, "김하늘"), (5, "김하늘"), (6, "김하늘")]),
        )
        .expect("room");
    let also = roster.classes[0].pupils.iter();
    let also: Vec<_> = also
        .map(|pupil| (pupil.number, pupil.also.join(",")))
        .collect();
    assert_eq!(
        also,
        [
            (Some(5), "셋째".to_owned()),
            (Some(6), String::new()),
            (Some(9), "아홉째".to_owned())
        ]
    );
}

#[test]
fn a_class_that_is_gone_is_put_in_again() {
    let (mut roster, id) = roster();
    assert!(roster.remove(id));
    assert!(!roster.remove(id));
    roster
        .replace(id, draft("가", &[(1, "한별")]))
        .expect("room");
    assert_eq!(class(&roster, id).name, "가");
}

#[test]
fn pupils_are_in_the_order_of_their_numbers() {
    let mut roster = Roster::default();
    let mut list = draft("", &[(12, "김하늘"), (3, "이바다"), (7, "최솔")]);
    list.pupils[0].number = None;
    roster.add(list).expect("room");
    let numbers: Vec<_> = roster.classes[0]
        .pupils
        .iter()
        .map(|pupil| pupil.number)
        .collect();
    assert_eq!(numbers, [Some(3), Some(7), None]);
}

#[test]
fn an_id_is_not_given_twice() {
    let (mut roster, id) = roster();
    let gone = pupil(&roster, id, "최솔").id;
    roster
        .replace(id, draft("", &[(1, "김하늘"), (2, "이바다")]))
        .expect("room");
    let who = Who {
        class: id,
        pupil: gone,
    };
    assert!(roster.get(who).is_none());
    // Not even after the app was closed in between.
    let mut roster = from_text(&to_text(&roster)).expect("a roster");
    roster
        .replace(id, draft("", &[(1, "김하늘"), (2, "이바다"), (4, "최솔")]))
        .expect("room");
    assert!(roster.get(who).is_none());
    assert_ne!(pupil(&roster, id, "최솔").id, gone);
    assert!(roster.remove(id));
    let mut roster = from_text(&to_text(&roster)).expect("a roster");
    let new = roster.add(draft("", &[(1, "한별")])).expect("room");
    assert_ne!(new, id);
    let who = Who {
        class: new,
        pupil: roster.classes[0].pupils[0].id,
    };
    assert_eq!(
        roster.get(who).map(|pupil| pupil.name.as_str()),
        Some("한별")
    );
}

#[test]
fn a_pupil_added_by_hand_gets_an_id_of_its_own() {
    let (mut roster, id) = roster();
    let new = |number, name: &str| NewPupil {
        number: Some(number),
        name: name.to_owned(),
        note: String::new(),
        left: false,
    };
    let who = roster.add_pupil(id, new(3, "한 별")).expect("room");
    let who = who.expect("the class");
    assert_eq!(
        roster.get(who).map(|pupil| pupil.name.as_str()),
        Some("한별")
    );
    assert_eq!(class(&roster, id).pupils[2].id, who.pupil);
    let ids: std::collections::HashSet<_> = class(&roster, id)
        .pupils
        .iter()
        .map(|pupil| pupil.id)
        .collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(roster.add_pupil(ClassId(999), new(3, "한별")), Ok(None));
}

#[test]
fn no_more_than_may_be_is_taken() {
    let mut roster = Roster::default();
    let pupil = NewPupil {
        number: None,
        name: "김하늘".to_owned(),
        note: String::new(),
        left: false,
    };
    let full = Draft {
        pupils: vec![pupil.clone(); MOST_PUPILS],
        ..Draft::default()
    };
    let more = Draft {
        pupils: vec![pupil.clone(); MOST_PUPILS + 1],
        ..Draft::default()
    };
    assert_eq!(roster.add(more.clone()).err(), Some(TooMany::Pupils));
    let id = roster.add(full).expect("room");
    assert_eq!(roster.add_pupil(id, pupil).err(), Some(TooMany::Pupils));
    let before = roster.clone();
    assert_eq!(roster.replace(id, more).err(), Some(TooMany::Pupils));
    assert!(
        roster == before,
        "a list that was refused has changed something"
    );
    for _ in 1..MOST_CLASSES {
        roster.add(Draft::default()).expect("room");
    }
    assert_eq!(roster.add(Draft::default()).err(), Some(TooMany::Classes));
    assert_eq!(roster.classes.len(), MOST_CLASSES);
}

#[test]
fn debug_tells_no_name() {
    let text = "김하늘반 명렬표\t\t\n번호\t이름\t비고\n1\t김하늘\t김하늘 전출\n1\t김하늘\t\n";
    let table = read(text).expect("a table");
    let drafts = table.drafts();
    let mut roster = Roster::default();
    let id = roster.add(drafts.classes[0].clone()).expect("room");
    roster.classes[0].pupils[0].also.push("김하늘".to_owned());
    roster.ours.push("김하늘 010-0000-1234".to_owned());
    let who = Who {
        class: id,
        pupil: roster.classes[0].pupils[0].id,
    };
    let broken = "{\"version\":1,\"classes\":[{\"id\":\"김하늘\"}]}";
    let odd = "{\"version\":1,\"classes\":[],\"김하늘\":\"김하늘\"}";
    let all = [
        format!("{table:#?}"),
        format!("{:?}", table.rows[2]),
        format!("{drafts:#?}"),
        format!("{:?}", drafts.classes[0]),
        format!("{:?}", drafts.classes[0].pupils[0]),
        format!("{roster:#?}"),
        format!("{:?}", roster.classes[0]),
        format!("{:?}", roster.classes[0].pupils[0]),
        format!("{who:?} {id:?}"),
        format!("{:?}", from_text(broken)),
        format!("{:?}", from_text(odd)),
        format!("{:?}", read("\u{1}")),
    ];
    for shown in all {
        assert_ne!(shown, "");
        for secret in ["김하늘", "\\u{", "명렬표", "0000", "전출"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1_000))]

    #[test]
    fn a_key_of_a_key_is_the_same(name in "\\PC{0,12}|[가-힣 ᄀ-ᇿ\u{200b}\u{3000}Ａ-ｚA-zΑ-ώ]{0,12}") {
        let once = key(&name);
        prop_assert_eq!(key(&once), once.clone());
        prop_assert!(!once.contains(char::is_whitespace));
        // What is shown is the same name.
        prop_assert_eq!(key(&shown(&name)), once);
        prop_assert_eq!(shown(&shown(&name)), shown(&name));
    }

    #[test]
    fn any_roster_reads_back(names in prop::collection::vec("\\PC{0,8}", 0..8), other in any::<String>()) {
        let mut roster = Roster::default();
        let pupils = names.iter().enumerate().map(|(at, name)| NewPupil {
            number: u16::try_from(at).ok().filter(|at| at % 3 != 0),
            name: name.clone(),
            note: other.clone(),
            left: at % 2 == 0,
        });
        let draft = Draft { name: other.clone(), pupils: pupils.collect(), ..Draft::default() };
        prop_assert!(roster.add(draft).is_ok());
        roster.ours.push(other);
        let back = from_text(&to_text(&roster));
        prop_assert!(back.is_ok_and(|back| back == roster));
    }

    #[test]
    fn no_text_makes_the_reading_fail(text in any::<String>()) {
        prop_assert!(from_text(&text).is_err());
        let _ = (key(&text), shown(&text));
    }
}
