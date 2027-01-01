//! What the user typed, read as a question.

mod common;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::*;
use jiff::civil::{Date, date};
use jiff::tz::TimeZone;
use proptest::prelude::*;
use rf_index::{Ask, Asked, ItemKind, Order, Part, Reads, as_korean, read_ask};

/// Reads bytes with `kb` and `mb`, and days in UTC. It is Thursday, the first of October.
struct Plain;

const TODAY: Date = date(2026, 10, 1);

fn begins(day: Date) -> SystemTime {
    day.to_zoned(TimeZone::UTC).unwrap().into()
}

impl Reads for Plain {
    fn size(&self, text: &str) -> Option<u64> {
        let text = text.to_ascii_lowercase();
        let (number, unit) = match (text.strip_suffix("kb"), text.strip_suffix("mb")) {
            (Some(number), _) => (number, 1 << 10),
            (_, Some(number)) => (number, 1 << 20),
            _ => (text.as_str(), 1),
        };
        number.trim().parse::<u64>().ok()?.checked_mul(unit)
    }

    fn days(&self, text: &str) -> Option<(Option<SystemTime>, Option<SystemTime>)> {
        let (first, next) = if text == "오늘" {
            (TODAY, TODAY.tomorrow().ok()?)
        } else if let Ok(day) = text.parse::<Date>() {
            (day, day.tomorrow().ok()?)
        } else if let Ok(month) = format!("{text}-01").parse::<Date>() {
            (month, month.last_of_month().tomorrow().ok()?)
        } else {
            let year = format!("{text}-01-01").parse::<Date>().ok()?;
            (year, year.last_of_year().tomorrow().ok()?)
        };
        Some((Some(begins(first)), Some(begins(next))))
    }

    fn today(&self) -> Date {
        TODAY
    }
}

fn read(text: &str) -> Asked {
    read_ask(text, "", &Plain)
}

/// What `text` asks for, all of which could be read.
fn ask(text: &str) -> Ask {
    let asked = read(text);
    assert_eq!(asked.wrong, [""; 0], "{text}");
    asked.ask
}

/// What `text` finds among `names`.
fn finds(names: &[&str], text: &str) -> Vec<String> {
    found(store(names), &ask(text))
}

/// What is found with `composing` at the end of `text`.
fn finds_composing(names: &[&str], text: &str, composing: &str) -> Vec<String> {
    found(store(names), &read_ask(text, composing, &Plain).ask)
}

#[test]
fn words_are_each_looked_for() {
    let names = ["2026 보고서.hwp", "보고서.hwp", "2026.txt"];
    for text in [
        "보고서 2026",
        "  2026\t보고서 ",
        "2026\u{3000}보고서",
        "2026 보고서.HWP",
    ] {
        assert_eq!(finds(&names, text), ["2026 보고서.hwp"], "{text}");
    }
    // A letter that is typed in two parts is the same one.
    assert_eq!(
        finds(&names, &decomposed("보고서 2026")),
        ["2026 보고서.hwp"]
    );
}

#[test]
fn a_phrase_keeps_its_spaces() {
    let names = ["my report.txt", "report my.txt", "a|b !c *.txt"];
    assert_eq!(finds(&names, "\"my report\""), ["my report.txt"]);
    assert_eq!(finds(&names, "my report").len(), 2);
    assert_eq!(finds(&names, "my\" rep\"ort"), ["my report.txt"]);
    // A sign in it is a letter.
    for text in ["\"a|b\"", "\"!c\"", "\"*\"", "\"*.txt\"", "z|\"a|b\""] {
        assert_eq!(finds(&names, text), ["a|b !c *.txt"], "{text}");
    }
    // And so is the name of a condition.
    let asked = read("\"ext:txt\"");
    assert_eq!(asked.ask.extensions.len(), 0);
    assert_eq!(asked.wrong, [""; 0]);
    assert_eq!(asked.ask.all.len(), 1);
}

#[test]
fn a_bar_joins_two_words() {
    let names = ["a.hwp", "b.hwp", "c.hwp", "a.txt"];
    for text in [
        "a|b hwp",
        "a | b hwp",
        "a| b hwp",
        "a |b hwp",
        "hwp a||b",
        "|a|b hwp",
    ] {
        assert_eq!(finds(&names, text), ["a.hwp", "b.hwp"], "{text}");
    }
    assert_eq!(finds(&names, "!a|b"), ["c.hwp"]);
    assert_eq!(finds(&names, "a*|c*"), ["a.hwp", "a.txt", "c.hwp"]);
    // Not typed to its end yet.
    assert_eq!(finds(&names, "a |"), ["a.hwp", "a.txt"]);
}

#[test]
fn a_sign_in_front_leaves_out() {
    let names = ["보고서.hwp", "보고서 사본.hwp", "a!.txt"];
    assert_eq!(finds(&names, "보고서 !사본"), ["보고서.hwp"]);
    assert_eq!(finds(&names, "보고서 !\"서 사\""), ["보고서.hwp"]);
    assert_eq!(finds(&names, "보고서 !*.hwp"), [""; 0]);
    assert_eq!(finds(&names, "!ext:hwp"), ["a!.txt"]);
    // Alone it asks for nothing, and further in it is a letter.
    assert_eq!(finds(&names, "보고서 !").len(), 2);
    assert_eq!(finds(&names, "a!"), ["a!.txt"]);
}

#[test]
fn a_star_matches_the_whole_name() {
    let names = ["a.hwp", "b.hwpx", "my a.hwp"];
    assert_eq!(finds(&names, "*.hwp"), ["a.hwp", "my a.hwp"]);
    assert_eq!(finds(&names, "a*"), ["a.hwp"]);
    assert_eq!(finds(&names, "?.hwp?"), ["b.hwpx"]);
    assert_eq!(finds(&names, "*.HWP* ?.*"), ["a.hwp", "b.hwpx"]);
    assert_eq!(finds(&names, "*").len(), 3);
}

#[test]
fn several_extensions() {
    let names = ["a.hwp", "b.PDF", "c.txt", "hwp", "pdf.hwp/"];
    for text in [
        "ext:hwp,pdf",
        "ext:hwp;pdf",
        "EXT:.hwp;*.pdf,",
        "ext:\"hwp, pdf\"",
    ] {
        assert_eq!(finds(&names, text), ["a.hwp", "b.PDF"], "{text}");
        assert_eq!(ask(text).extensions, [["hwp", "pdf"]], "{text}");
    }
    // Each is a condition of its own.
    assert_eq!(finds(&names, "ext:hwp,pdf ext:pdf"), ["b.PDF"]);
    assert_eq!(finds(&names, "ext:hwp ext:pdf"), [""; 0]);
    assert_eq!(finds(&names, "ext:pdf|c"), ["b.PDF", "c.txt"]);
    assert_eq!(finds(&names, "ext:").len(), 5);
    assert_eq!(finds(&names, "ext:,").len(), 5);
}

#[test]
fn a_kind_leaves_the_others_out() {
    use ItemKind::{File, Folder, Link};
    let names = ["a.txt", "a/b.txt"];
    assert_eq!(finds(&names, "file: a"), ["a.txt"]);
    assert_eq!(finds(&names, "file:a"), ["a.txt"]);
    assert_eq!(finds(&names, "folder:"), ["a"]);
    assert_eq!(finds(&names, "Folder:b"), [""; 0]);
    assert_eq!(finds(&names, "!folder:"), ["a.txt", "a/b.txt"]);
    assert_eq!(finds(&names, "file: folder:"), [""; 0]);
    assert_eq!(ask("file:").not_kinds, [Folder, Link]);
    assert_eq!(ask("folder:").not_kinds, [File, Link]);
    assert_eq!(ask("!file:").not_kinds, [File]);
    assert_eq!(ask("file: file:").not_kinds, [Folder, Link]);
}

#[test]
fn a_size_with_a_sign() {
    let kb = 1 << 10;
    for (text, size) in [
        ("size:>10mb", (Some((10 << 20) + 1), None)),
        ("size:>=10mb", (Some(10 << 20), None)),
        ("size:<1kb", (None, Some(kb - 1))),
        ("size:<=1kb", (None, Some(kb))),
        ("size:1kb", (Some(kb), Some(kb))),
        ("size:=1KB", (Some(kb), Some(kb))),
        ("size:1kb..2kb", (Some(kb), Some(2 * kb))),
        ("size:1kb..", (Some(kb), None)),
        ("size:..1kb", (None, Some(kb))),
        ("size:>1kb size:<1mb", (Some(kb + 1), Some((1 << 20) - 1))),
        ("size:>1kb size:>2kb", (Some(2 * kb + 1), None)),
        ("size:", (None, None)),
        ("size:>", (None, None)),
        ("size:..", (None, None)),
    ] {
        assert_eq!(ask(text).size, size, "{text}");
        assert_eq!(ask(text).all.len(), 0);
    }
    let names = ["a", "b/"];
    // There is no size below none.
    assert_eq!(finds(&names, "size:<0"), [""; 0]);
    assert_eq!(finds(&names, "size:0"), ["a"]);
    assert_eq!(finds(&names, "size:>18446744073709551615"), [""; 0]);
}

#[test]
fn days_as_they_are_typed() {
    let day = |month, day| Some(begins(date(2026, month, day)));
    for (text, days) in [
        ("dm:today", (day(10, 1), day(10, 2))),
        ("DM:Yesterday", (day(9, 30), day(10, 1))),
        ("dm:오늘", (day(10, 1), day(10, 2))),
        ("dm:thismonth", (day(10, 1), day(11, 1))),
        ("dm:thisyear", (day(1, 1), Some(begins(date(2027, 1, 1))))),
        ("dm:2026-10", (day(10, 1), day(11, 1))),
        ("dm:2026-10-05", (day(10, 5), day(10, 6))),
        ("dm:2026-10-01..2026-10-31", (day(10, 1), day(11, 1))),
        ("dm:2026-08..yesterday", (day(8, 1), day(10, 1))),
        ("dm:..2026-10-31", (None, day(11, 1))),
        ("dm:2026-10-05..", (day(10, 5), None)),
        ("dm:>2026-10-05", (day(10, 6), None)),
        ("dm:>=2026-10-05", (day(10, 5), None)),
        ("dm:<2026-10-05", (None, day(10, 5))),
        ("dm:<=2026-10-05", (None, day(10, 6))),
        ("dm:>2026-09 dm:<2026-10-05", (day(10, 1), day(10, 5))),
        ("dm:", (None, None)),
    ] {
        assert_eq!(ask(text).modified, days, "{text}");
        assert_eq!(ask(text).created, (None, None));
    }
}

#[test]
fn this_week_begins_on_monday() {
    /// The same on another day.
    struct On(Date);
    impl Reads for On {
        fn size(&self, _: &str) -> Option<u64> {
            None
        }
        fn days(&self, text: &str) -> Option<(Option<SystemTime>, Option<SystemTime>)> {
            Plain.days(text)
        }
        fn today(&self) -> Date {
            self.0
        }
    }
    let week = (
        Some(begins(date(2026, 9, 28))),
        Some(begins(date(2026, 10, 5))),
    );
    for day in [date(2026, 9, 28), TODAY, date(2026, 10, 4)] {
        let asked = read_ask("dm:thisweek", "", &On(day));
        assert_eq!(asked.ask.modified, week, "{day}");
    }
    let next = read_ask("dm:thisweek", "", &On(date(2026, 10, 5)));
    assert_eq!(next.ask.modified.0, week.1);
}

#[test]
fn a_slash_looks_in_the_path() {
    let names = ["수업/1학기/시험.hwp", "시험/수업.hwp", "시험.hwp"];
    for text in [
        "1학기/시험",
        "1학기\\시험",
        "수업/ 1학기/ 시험.hwp",
        "path:1학기 시험",
    ] {
        assert_eq!(finds(&names, text), ["수업/1학기/시험.hwp"], "{text}");
    }
    assert_eq!(
        finds(&names, "path:수업 !수업 ext:hwp"),
        ["수업/1학기/시험.hwp"]
    );
    assert_eq!(finds(&names, "!path:수업"), ["시험", "시험.hwp"]);
    assert_eq!(finds(&names, "path:").len(), 6);
    assert_eq!(
        finds(&names, "path:학기/시 | path:시험/수"),
        ["수업/1학기/시험.hwp", "시험/수업.hwp"]
    );
}

#[test]
fn a_wrong_value_is_looked_for_as_a_name_and_told() {
    for text in [
        "size:abc",
        "size:>abc",
        "size:1kb..abc",
        "dm:soon",
        "dm:2026-13",
        "!size:1kb",
        "!dm:today",
    ] {
        let asked = read(&format!("x {text}"));
        let typed = text.trim_start_matches('!');
        assert_eq!(asked.wrong, [typed], "{text}");
        assert_eq!(asked.ask.size, (None, None));
        assert_eq!(asked.ask.modified, (None, None));
        let [_, group] = &asked.ask.all[..] else {
            panic!("{text}")
        };
        assert_eq!(group.parts, [Part::Has(typed.to_lowercase())]);
        assert_eq!(group.not, text.starts_with('!'));
    }
    // One of two words is told alone.
    assert_eq!(read("a|size:1kb").wrong, ["size:1kb"]);
    // What is no condition is a name.
    for text in ["re: hello", "C:", "http:x", "regex:a", "dc:today"] {
        let asked = read(text);
        assert_eq!(asked.wrong, [""; 0]);
        assert!(!asked.ask.all.is_empty(), "{text}");
    }
}

#[test]
fn a_pasted_list_of_paths_is_told_where_it_gets_too_long() {
    let paths: Vec<String> = (0..1_000).map(|at| format!("C:\\Docs\\{at}.TXT")).collect();
    let paths_in = |asked: &Asked| {
        let parts = asked.ask.all.iter().flat_map(|group| &group.parts);
        parts.filter(|part| matches!(part, Part::InPath(_))).count()
    };
    let most = read(&paths[..61].join(" "));
    assert_eq!((paths_in(&most), most.wrong.len()), (61, 0));
    for between in [" ", "\n", " !", "|"] {
        let asked = read(&paths.join(between));
        assert_eq!(paths_in(&asked), 61, "{between:?}");
        assert_eq!(asked.wrong, paths[61..], "{between:?}");
        let parts = asked.ask.all.iter().flat_map(|group| &group.parts);
        let last = Part::Has("c:\\docs\\999.txt".into());
        assert_eq!((parts.clone().count(), parts.last()), (1_000, Some(&last)));
    }
    // So is a condition, and a word of the name is none of them.
    let text = format!("{} path:school name", paths[..61].join(" "));
    let asked = read(&text);
    assert_eq!(asked.wrong, ["path:school"]);
    assert_eq!(asked.ask.all[62].parts, [Part::Has("name".into())]);
    // Nor is there one more for what an input method has not finished.
    let asked = read_ask(&paths[..61].join(" "), "/각", &Plain);
    assert_eq!((paths_in(&asked), asked.wrong.len()), (61, 0));
}

#[test]
fn a_composing_syllable_also_matches_without_its_final() {
    let names = ["보고서.hwp", "보곳.hwp", "보물.hwp"];
    assert_eq!(
        finds_composing(&names, "보", "곳"),
        ["보고서.hwp", "보곳.hwp"]
    );
    assert_eq!(
        finds_composing(&names, "", "보곳"),
        ["보고서.hwp", "보곳.hwp"]
    );
    // What is done is done.
    assert_eq!(finds_composing(&names, "보곳", ""), ["보곳.hwp"]);
    assert_eq!(finds_composing(&names, "보고", "서"), ["보고서.hwp"]);
    // Of two last consonants the second may still go.
    assert_eq!(
        finds_composing(&["닭.txt", "달걀.txt", "다.txt"], "", "닭"),
        ["달걀.txt", "닭.txt"]
    );
    // Only of the last word, and whatever that is.
    assert_eq!(finds_composing(&names, "hwp 보", "곳").len(), 2);
    assert_eq!(finds_composing(&names, "x|보", "곳").len(), 2);
    assert_eq!(finds_composing(&names, "file:보", "곳").len(), 2);
    assert_eq!(finds_composing(&names, "보*", "곳").len(), 0);
    assert_eq!(
        finds_composing(&["보곳/a", "보고서/b"], "path:보", "곳").len(),
        4
    );
    assert_eq!(
        finds_composing(&["보곳/a", "x보고서/b"], "/보", "곳"),
        ["보곳", "보곳/a"]
    );
    // What is left out is no more than what is there.
    assert_eq!(
        finds_composing(&names, "!보", "곳"),
        ["보고서.hwp", "보물.hwp"]
    );
}

#[test]
fn a_lone_jamo_at_the_end_is_left_out() {
    let names = ["보고서.hwp", "보물.hwp"];
    assert_eq!(finds_composing(&names, "보고", "ㅅ"), ["보고서.hwp"]);
    assert_eq!(finds_composing(&names, "", "ㅂ").len(), 2);
    assert!(read_ask("", "ㅂ", &Plain).ask.is_empty());
    assert_eq!(finds_composing(&names, "보물 ", "ㅎ"), ["보물.hwp"]);
    // Who typed one and went on means it.
    assert_eq!(finds(&["ㅋㅋㅋ.txt", "a.txt"], "ㅋㅋ"), ["ㅋㅋㅋ.txt"]);
}

#[test]
fn an_unclosed_quote_goes_to_the_end() {
    let names = ["my report.txt", "report my.txt"];
    assert_eq!(finds(&names, "\"my rep"), ["my report.txt"]);
    assert_eq!(finds(&names, "txt \"my rep"), ["my report.txt"]);
    assert_eq!(finds(&names, "txt \"").len(), 2);
}

#[test]
fn an_empty_text_asks_for_nothing() {
    for text in [
        "",
        "  ",
        "\"",
        "\"\"",
        "!",
        "|",
        "! |",
        "\"\" \"",
        "ext:",
        "size:> path:",
    ] {
        let asked = read(text);
        assert!(asked.ask.is_empty(), "{text}");
        assert_eq!(asked.wrong, [""; 0], "{text}");
    }
    assert!(!read("a").ask.is_empty());
    assert!(!read("file:").ask.is_empty());
    assert!(!read("size:1").ask.is_empty());
}

#[test]
fn a_question_finds_what_it_says() {
    let mut store = store(&["학교/수업/"]);
    let school = store.find(&at("학교/수업")).unwrap();
    for (name, size, days) in [
        ("2026 보고서.hwp", 20 << 20, 0),
        ("2026 보고서 사본.hwp", 20 << 20, 0),
        ("2026 보고서.pdf", 1 << 10, 0),
        ("보고서.hwp", 20 << 20, 400),
    ] {
        let modified = begins(TODAY) + Duration::from_hours(1);
        let item = rf_index::Item {
            size,
            modified: modified.checked_sub(Duration::from_hours(days * 24)),
            ..file(name)
        };
        store.put(school, item).unwrap();
    }
    let index = index(store);
    let text = "보고서 !사본 ext:hwp;hwpx size:>10mb dm:thisweek path:학교";
    assert_eq!(
        found_in(&index, &ask(text), Order::Best),
        ["학교/수업/2026 보고서.hwp"]
    );
    assert!(begins(TODAY) > UNIX_EPOCH);
}

// ---- The keyboard ---------------------------------------------------------------------------------------

#[test]
fn tkwls_becomes_sajin() {
    for (keys, text) in [
        ("tkwls", "사진"),
        ("qhrhtj", "보고서"),
        ("gksrmf", "한글"),
        ("Rhc", "꽃"),
        ("dhkd", "왕"),
        ("rhkwp", "과제"),
        ("dmldml", "의의"),
        ("ehdanf dkssud.gwp", ""),
        ("2026 qhrhtj.1", "2026 보고서.1"),
        ("TKWLS", "싸찐"),
        ("ekfr", "닭"),
        ("ekfrdms", "닭은"),
        ("ekfrl", "달기"),
    ] {
        let expected = Some(text.to_owned()).filter(|text| !text.is_empty());
        assert_eq!(as_korean(keys), expected, "{keys}");
    }
}

#[test]
fn a_final_moves_to_the_next_syllable() {
    assert_eq!(as_korean("rkatkd").as_deref(), Some("감상"));
    assert_eq!(as_korean("rkatk").as_deref(), Some("감사"));
    assert_eq!(as_korean("dkswdk").as_deref(), Some("앉아"));
    assert_eq!(as_korean("dkswk").as_deref(), Some("안자"));
    assert_eq!(as_korean("dlTek").as_deref(), Some("있다"));
    assert_eq!(as_korean("dlTj").as_deref(), Some("이써"));
    // Two that are never the last ones together.
    assert_eq!(as_korean("dkEkf").as_deref(), Some("아딸"));
}

#[test]
fn english_words_make_no_korean() {
    for text in [
        "report", "photo", "a", "r", "kk", "readme", "", "2026", " ", "사진", "사진r", "é",
    ] {
        assert_eq!(as_korean(text), None, "{text}");
    }
    assert_eq!(as_korean("사진 tkwls").as_deref(), Some("사진 사진"));
}

/// The keys of each letter, as they are printed on a keyboard: written here again, by the letters.
const KEYS: &str = "\
    ㄱr ㄲR ㄳrt ㄴs ㄵsw ㄶsg ㄷe ㄸE ㄹf ㄺfr ㄻfa ㄼfq ㄽft ㄾfx ㄿfv ㅀfg ㅁa ㅂq ㅃQ ㅄqt ㅅt ㅆT \
    ㅇd ㅈw ㅉW ㅊc ㅋz ㅌx ㅍv ㅎg ㅏk ㅐo ㅑi ㅒO ㅓj ㅔp ㅕu ㅖP ㅗh ㅘhk ㅙho ㅚhl ㅛy ㅜn ㅝnj ㅞnp \
    ㅟnl ㅠb ㅡm ㅢml ㅣl";

const FIRST: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const VOWELS: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";
const LAST: &str = "ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";

fn keys_of(syllable: char) -> String {
    let place = syllable as usize - '가' as usize;
    let key = |letters: &str, at: usize| {
        let letter = letters.chars().nth(at).unwrap();
        KEYS.split(' ')
            .find_map(|key| key.strip_prefix(letter))
            .unwrap()
    };
    let last = match place % 28 {
        0 => "",
        at => key(LAST, at - 1),
    };
    [key(FIRST, place / 588), key(VOWELS, place % 588 / 28), last].concat()
}

#[test]
fn every_syllable_has_its_keys() {
    for syllable in '가'..='힣' {
        assert_eq!(as_korean(&keys_of(syllable)), Some(syllable.to_string()));
    }
}

proptest! {
    #[test]
    fn any_text_reads_without_a_panic(
        text in r#"([ "!|*?:/\\.<>=,;]|[a-zA-Z0-9]{1,3}|ext:|size:|dm:|path:|file:|folder:|[가-힣ㄱ-ㅣ]|\PC){0,24}"#,
        composing in "[ㄱ-ㅣ가-힣 a\"!]{0,3}",
    ) {
        let asked = read_ask(&text, &composing, &Plain);
        let index = index(store(&["a.txt", "보고서/사진.hwp"]));
        let found = found_in(&index, &asked.ask, Order::Best);
        prop_assert!(found.len() <= 3);
        as_korean(&text);
    }

    #[test]
    fn syllables_typed_by_their_keys_come_back(text in "[가-힣]{1,8}( [가-힣]{1,8}){0,2}") {
        let keys: String = text
            .chars()
            .map(|sign| if sign == ' ' { " ".to_owned() } else { keys_of(sign) })
            .collect();
        prop_assert_eq!(as_korean(&keys), Some(text));
    }
}
