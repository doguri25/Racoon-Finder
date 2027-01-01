use serde_json::{Value, json};

use super::*;
use crate::NoVeil;
use crate::testing::{Hides, spoil};

fn asked() -> Vec<Asked> {
    [(70, "보고서", "hwpx"), (71, "b", "pdf"), (72, "c", "")]
        .into_iter()
        .map(|(id, stem, extension)| Asked {
            id,
            stem: stem.to_owned(),
            extension: extension.to_owned(),
        })
        .collect()
}

/// What is proposed for the three, in their order.
fn proposed(names: &Value, veil: &dyn Veil) -> Vec<Option<String>> {
    let answer = json!({"names": names}).to_string();
    let names = read(&answer, &asked(), veil).expect("an answer");
    let ids: Vec<u32> = names.iter().map(|name| name.id).collect();
    assert_eq!(ids, [70, 71, 72]);
    names.into_iter().map(|name| name.stem).collect()
}

/// What is proposed for the first when the answer calls it `stem`.
fn first(stem: &str) -> Option<String> {
    proposed(&json!([{"id": 1, "stem": stem}]), &NoVeil).swap_remove(0)
}

#[test]
fn every_file_has_its_line() {
    let names =
        json!([{"id": 2, "stem": "둘째"}, {"id": 1, "stem": "첫째"}, {"id": 3, "stem": null}]);
    assert_eq!(
        proposed(&names, &NoVeil),
        [Some("첫째".to_owned()), Some("둘째".to_owned()), None]
    );
    assert_eq!(proposed(&json!([]), &NoVeil), [None, None, None]);
}

#[test]
fn an_unknown_or_twice_given_id_is_dropped() {
    let names = json!([
        {"id": 1, "stem": "a"}, {"id": 0, "stem": "zero"}, {"id": 4, "stem": "four"}, {"id": 70, "stem": "seventy"},
        {"id": -1, "stem": "less"}, {"id": 999_999_999_999_u64, "stem": "more"}, {"id": 2, "stem": "x"},
        {"id": 2, "stem": "y"},
    ]);
    // Which of the two was meant nobody knows.
    assert_eq!(
        proposed(&names, &NoVeil),
        [Some("a".to_owned()), None, None]
    );
}

/// A thousand lines for three files are no more than three names.
#[test]
fn a_thousand_lines_are_three_names() {
    let names: Vec<Value> = (1..=1_000)
        .map(|id| json!({"id": id, "stem": format!("n{id}")}))
        .collect();
    assert_eq!(
        proposed(&json!(names), &NoVeil),
        ["n1", "n2", "n3"].map(|name| Some(name.to_owned()))
    );
}

#[test]
fn a_line_of_another_form_is_dropped_alone() {
    let names = json!([
        {"id": 1, "stem": "a", "extension": "exe"}, {"id": 2, "stem": "b"}, {"id": 3}, null, "c", {"stem": "d"},
        {"id": "3", "stem": "e"}, {"id": 3.0, "stem": ["f"]},
    ]);
    assert_eq!(
        proposed(&names, &NoVeil),
        [None, Some("b".to_owned()), None]
    );
    for odd in [
        "",
        "null",
        "[]",
        "{}",
        "{\"names\": {}}",
        "{\"names\": [], \"note\": 1}",
        "sorry",
    ] {
        assert_eq!(
            read(odd, &asked(), &NoVeil).err(),
            Some(Trouble::Unusable),
            "{odd}"
        );
    }
}

#[test]
fn a_name_with_a_way_is_dropped() {
    for way in [
        "../../outside",
        "a/b",
        "/etc/passwd",
        "C:\\Windows\\a",
        "a\\b",
        "a:b",
        "..",
        ".",
        "\\\\server\\a",
        "a\u{2f}b",
    ] {
        assert_eq!(first(way), None, "{way}");
    }
    // Signs that only look like one are in no way.
    assert_eq!(first("3∶2 비율").as_deref(), Some("3∶2 비율"));
}

#[test]
fn a_name_is_cleaned_or_dropped() {
    for odd in [
        "",
        " ",
        "a\u{202e}gpj",
        "a\u{200b}b",
        "a\nb",
        "\u{0}",
        "trailing. ",
        "trailing.",
        " a",
        ".hidden",
        "a\u{3164}",
    ] {
        assert_eq!(first(odd), None, "{odd:?}");
    }
    assert_eq!(
        first("2027-01-01 가정통신문 (안내)").as_deref(),
        Some("2027-01-01 가정통신문 (안내)")
    );
}

/// What Windows keeps for its devices, with and without an ending, and what no disk takes.
#[test]
fn names_that_no_file_can_have_are_dropped() {
    for device in [
        "con", "CON", "Prn", "aux", "NUL", "com1", "COM9", "lpt1", "LPT²", "CONIN$", "conout$",
        "nul.txt", "con .a",
    ] {
        assert_eq!(first(device), None, "{device}");
    }
    for name in ["console", "com", "com0", "com10", "lpt", "a con", "null"] {
        assert_eq!(first(name).as_deref(), Some(name));
    }
    assert_eq!(first(&"x".repeat(256)), None);
    assert!(first(&"x".repeat(200)).is_some());
}

/// The app puts the ending behind a name itself. A service that writes it too means the same one, and one
/// that writes another gets a name with a dot in it.
#[test]
fn the_extension_is_never_taken() {
    let names = json!([
        {"id": 1, "stem": "안내.hwpx"}, {"id": 2, "stem": "report.exe"}, {"id": 3, "stem": "a.exe"},
    ]);
    let names = proposed(&names, &NoVeil);
    // Nothing comes behind the third, so what stands behind its dot would be its ending.
    assert_eq!(
        names,
        [Some("안내"), Some("report.exe"), None].map(|name| name.map(str::to_owned))
    );
    assert_eq!(first("안내.HWPX").as_deref(), Some("안내"));
    // What is left without it is looked at again.
    assert_eq!(first("안내..hwpx"), None);
    assert_eq!(first(".hwpx"), None);
    assert_eq!(first("nul.hwpx"), None);
}

/// A file without an ending gets none by its name either: a text that is called `메모.bat` is run by a click.
#[test]
fn a_file_without_an_extension_gets_none() {
    let veil = Hides::new(&["minsu@school.example"]);
    let third = |stem: &str| proposed(&json!([{"id": 3, "stem": stem}]), &veil).swap_remove(2);
    for odd in [
        "메모.bat",
        "메모.BAT",
        "메모.hwpx.lnk",
        "2027.01.01 메모",
        "v1.2 메모",
        // The dot can also come back with what was hidden.
        "학생1",
    ] {
        assert_eq!(third(odd), None, "{odd}");
    }
    assert_eq!(third("2027-01-01 메모").as_deref(), Some("2027-01-01 메모"));
}

#[test]
fn a_token_it_does_not_know_drops_the_name() {
    let veil = Hides::new(&["김하늘", "a/b"]);
    let names = json!([
        {"id": 1, "stem": "학생1_독후감"}, {"id": 2, "stem": "학생7_독후감"}, {"id": 3, "stem": "학생2_독후감"},
    ]);
    // What comes back with a name is looked at as the rest is.
    assert_eq!(
        proposed(&names, &veil),
        [Some("김하늘_독후감".to_owned()), None, None]
    );
}

#[test]
fn what_is_no_answer_does_no_harm() {
    let answer = json!({"names": [
        {"id": 1, "stem": "가정통신문"}, {"id": 2, "stem": "b"}, {"id": 3, "stem": null},
    ]})
    .to_string();
    let mut taken = 0;
    spoil(&answer, 20_000, |odd| {
        if let Ok(names) = read(odd, &asked(), &Hides::new(&["이바다"])) {
            assert_eq!(names.len(), 3);
            for stem in names.iter().filter_map(|name| name.stem.as_ref()) {
                taken += 1;
                assert!(!stem.contains(['/', '\\', ':', '\u{0}', '\u{202e}']) && !stem.is_empty());
            }
        }
    });
    assert!(taken > 0, "some of them are still an answer");
}
