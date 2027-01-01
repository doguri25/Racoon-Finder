use serde_json::{Value, json};

use super::*;
use crate::testing::{Hides, conditions, nothing_asked, spoil, with};
use crate::{NoVeil, TooMuch};

fn asked(pairs: &[(&str, Value)]) -> Result<Conditions, Trouble> {
    let answer = pairs.iter().fold(nothing_asked(), |answer, (key, value)| {
        with(answer, key, value.clone())
    });
    conditions(&answer)
}

#[test]
fn every_condition_comes_back() {
    let found = asked(&[
        ("name", json!("*보고서*.hwp;*보고서*.hwpx")),
        ("content", json!("예산")),
        ("content_regex", json!(true)),
        ("match_case", json!(true)),
        ("kind", json!("documents")),
        ("size_min_bytes", json!(10_485_760)),
        ("size_max_bytes", json!(u64::MAX)),
        ("date_by", json!("created")),
        ("from", json!("2026-12-01")),
        ("until", json!("2026-12-31")),
        ("readonly", json!(true)),
        ("hidden", json!(true)),
        ("system", json!(true)),
        ("depth", json!(0)),
        ("excluded", json!(["백업", "node_*"])),
        ("cannot", json!(["가장 큰 것 10개"])),
    ])
    .expect("the conditions");
    assert_eq!(found.name.as_deref(), Some("*보고서*.hwp;*보고서*.hwpx"));
    assert_eq!(
        (found.name_by, found.kind),
        (NameBy::Wildcards, Items::Documents)
    );
    assert_eq!(found.content.as_deref(), Some("예산"));
    assert!(found.content_regex && found.match_case);
    assert_eq!(
        (found.size_min, found.size_max),
        (Some(10_485_760), Some(u64::MAX))
    );
    assert_eq!(found.date_by, DateBy::Created);
    assert_eq!(
        (found.from, found.until),
        (
            Some(Date::constant(2026, 12, 1)),
            Some(Date::constant(2026, 12, 31))
        )
    );
    assert!(found.readonly && found.hidden && found.system && !found.no_system);
    assert_eq!(found.depth, Some(0));
    assert_eq!(found.excluded, ["백업", "node_*"]);
    assert_eq!(found.cannot, ["가장 큰 것 10개"]);
}

#[test]
fn what_was_not_asked_is_left_open() {
    let found = asked(&[
        ("name", json!("")),
        ("from", json!("")),
        ("excluded", json!([""])),
    ]);
    let found = found.expect("the conditions");
    assert_eq!((found.name, found.content, found.from), (None, None, None));
    assert_eq!(
        (found.size_min, found.size_max, found.depth),
        (None, None, None)
    );
    assert!(found.excluded.is_empty() && found.cannot.is_empty());
    assert_eq!(found.kind, Items::All);
}

#[test]
fn dates_sizes_and_depths_out_of_bounds_are_refused() {
    for odd in [
        &[("from", json!("2026-13-01"))][..],
        &[("from", json!("2026-02-30"))],
        &[("from", json!("20261201"))],
        &[("from", json!("2026-12-01T00:00"))],
        &[("from", json!("26-12-01"))],
        &[("from", json!("last month"))],
        &[("from", json!("+12026-12-1"))],
        &[("until", json!("1899-12-31"))],
        &[("until", json!("9999-01-01"))],
        &[
            ("from", json!("2026-12-02")),
            ("until", json!("2026-12-01")),
        ],
        &[("size_min_bytes", json!(-1))],
        &[("size_min_bytes", json!(1.5))],
        &[("size_max_bytes", json!(1e30))],
        &[("size_min_bytes", json!("10MB"))],
        &[("size_min_bytes", json!(2)), ("size_max_bytes", json!(1))],
        &[("depth", json!(-1))],
        &[("depth", json!(4_294_967_296_u64))],
    ] {
        assert_eq!(asked(odd).err(), Some(Trouble::Unusable), "{odd:?}");
    }
    for fine in [
        &[
            ("from", json!("1900-01-01")),
            ("until", json!("9998-12-31")),
        ][..],
        &[
            ("from", json!("2028-02-29")),
            ("until", json!("2028-02-29")),
        ],
        &[("size_min_bytes", json!(0)), ("size_max_bytes", json!(0))],
        &[("depth", json!(u32::MAX))],
    ] {
        assert!(asked(fine).is_ok(), "{fine:?}");
    }
}

#[test]
fn another_form_is_refused() {
    let whole = nothing_asked();
    let mut less = whole.clone();
    less.as_object_mut().expect("an object").remove("until");
    for odd in [
        // A field that is missing is not one that was left open.
        less,
        with(whole.clone(), "sort", json!("size")),
        with(whole.clone(), "kind", json!("labels")),
        with(whole.clone(), "kind", json!(null)),
        with(whole.clone(), "name_by", json!("")),
        with(whole.clone(), "hidden", json!("yes")),
        json!([whole.clone()]),
        json!({"conditions": whole}),
        json!(null),
    ] {
        assert_eq!(conditions(&odd).err(), Some(Trouble::Unusable), "{odd}");
    }
    for odd in ["", "Here you are: {}", "{}", "{\"name\": "] {
        assert_eq!(
            read(odd, true, &NoVeil).err(),
            Some(Trouble::Unusable),
            "{odd}"
        );
    }
}

/// What fills a field is one line, and all of it is seen.
#[test]
fn hidden_letters_and_endless_texts_are_refused() {
    let long = "가".repeat(1_001);
    for (key, odd) in [
        ("name", json!("a\u{202e}fdp.exe")),
        ("name", json!("a\nb")),
        ("name", json!("a\u{0}")),
        ("name", json!(long)),
        ("content", json!("a\u{200b}")),
        ("content", json!(long)),
        ("excluded", json!(["a;b"])),
        ("excluded", json!(["a\tb"])),
        ("excluded", json!(["가".repeat(600), "나".repeat(600)])),
    ] {
        assert_eq!(asked(&[(key, odd)]).err(), Some(Trouble::Unusable), "{key}");
    }
    assert!(asked(&[("name", json!("가".repeat(1_000)))]).is_ok());
}

/// Only Windows has files of the system by a mark. Elsewhere it is one of the things that cannot be done.
#[test]
fn system_off_windows_is_told_as_cannot() {
    let answer = with(nothing_asked(), "system", json!(true)).to_string();
    let found = read(&answer, false, &NoVeil).expect("the conditions");
    assert!(!found.system && found.no_system);
    let found = read(&nothing_asked().to_string(), false, &NoVeil).expect("the conditions");
    assert!(!found.system && !found.no_system);
}

#[test]
fn what_cannot_be_done_is_a_few_short_lines() {
    let many: Vec<String> = (0..9)
        .map(|number| format!("{number}\u{202e}\n줄\u{0}"))
        .collect();
    let found = asked(&[("cannot", json!(many))]).expect("the conditions");
    assert_eq!(found.cannot, ["0 줄", "1 줄", "2 줄", "3 줄", "4 줄"]);
    let found = asked(&[("cannot", json!(["", " ", "\u{200b}", "가".repeat(300)]))]);
    let found = found.expect("the conditions");
    assert_eq!(found.cannot, ["가".repeat(100)]);
}

/// The fast model of one service writes them so at times.
#[test]
fn capitals_in_an_enum_do_not_matter() {
    let found = asked(&[
        ("name_by", json!("Wildcards")),
        ("kind", json!("PICTURES")),
        ("date_by", json!("Created")),
        ("name", json!("IMG_*.JPG")),
    ])
    .expect("the conditions");
    assert_eq!(
        (found.name_by, found.kind),
        (NameBy::Wildcards, Items::Pictures)
    );
    assert_eq!(found.date_by, DateBy::Created);
    // In a text they do.
    assert_eq!(found.name.as_deref(), Some("IMG_*.JPG"));
}

#[test]
fn hidden_names_come_back_into_the_conditions() {
    let veil = Hides::new(&["이바다"]);
    let answer = with(nothing_asked(), "name", json!("*학생1*.hwpx"));
    let answer = with(answer, "excluded", json!(["학생1"]));
    let answer = with(answer, "cannot", json!(["학생1이 만든 것"]));
    let found = read(&answer.to_string(), true, &veil).expect("the conditions");
    assert_eq!(found.name.as_deref(), Some("*이바다*.hwpx"));
    assert_eq!(found.excluded, ["이바다"]);
    assert_eq!(found.cannot, ["이바다이 만든 것"]);
    // Somebody that is not there would be looked for in vain.
    for key in ["name", "content"] {
        let answer = with(nothing_asked(), key, json!("*학생7*"));
        let found = read(&answer.to_string(), true, &veil);
        assert_eq!(found.err(), Some(Trouble::Unusable), "{key}");
    }
}

/// What was hidden is a text, also where it comes back into an expression.
#[test]
fn a_hidden_value_is_itself_in_a_pattern() {
    let veil = Hides::new(&["(02) 123-4567"]);
    let found = |name_by: &str, content_regex: bool| {
        let answer = with(nothing_asked(), "name", json!("^학생1.*"));
        let answer = with(answer, "name_by", json!(name_by));
        let answer = with(answer, "content", json!("학생1$"));
        let answer = with(answer, "content_regex", json!(content_regex));
        let found = read(&answer.to_string(), true, &veil).expect("the conditions");
        (found.name, found.content)
    };
    let both = |name: &str, content: &str| (Some(name.to_owned()), Some(content.to_owned()));
    assert_eq!(
        found("regex", true),
        both(r"^\(02\) 123-4567.*", r"\(02\) 123-4567$")
    );
    assert_eq!(
        found("regex", false),
        both(r"^\(02\) 123-4567.*", "(02) 123-4567$")
    );
    assert_eq!(
        found("text", true),
        both("^(02) 123-4567.*", r"\(02\) 123-4567$")
    );
    assert_eq!(
        found("wildcards", false),
        both("^(02) 123-4567.*", "(02) 123-4567$")
    );
}

#[test]
fn what_is_no_answer_does_no_harm() {
    let answer = with(nothing_asked(), "name", json!("*보고서*"));
    let answer = with(answer, "from", json!("2026-12-01"));
    let answer = with(answer, "excluded", json!(["가", "나"])).to_string();
    let mut taken = 0;
    spoil(&answer, 20_000, |odd| {
        if let Ok(found) = read(odd, false, &Hides::new(&["이바다"])) {
            taken += 1;
            assert!(found.cannot.len() <= 5 && !found.system);
            assert!(
                found
                    .name
                    .is_none_or(|name| !name.contains(['\u{202e}', '\n', '\u{0}']))
            );
        }
    });
    assert!(taken > 0, "some of them are still an answer");
}

#[test]
fn a_sentence_has_a_limit() {
    let crate::Errand::Find(wish) = crate::testing::search(&"가".repeat(501)) else {
        panic!("a search");
    };
    assert_eq!(wish.fits(), Err(TooMuch::Sentence { most: 500 }));
}
