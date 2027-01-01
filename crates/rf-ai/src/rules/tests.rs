use rf_rename::{Act, Item, Letters, Outcome, Part, Place, Rule, Variable};
use serde_json::{Value, json};

use super::*;
use crate::NoVeil;
use crate::testing::{Hides, spoil, with};

fn rules(rules: &Value) -> Result<Vec<Rule>, Trouble> {
    read(&json!({"rules": rules}).to_string(), &NoVeil)
}

/// One of each kind, as the form wants it.
fn all() -> Vec<(Value, Act)> {
    let text = |text: &str| text.to_owned();
    vec![
        (
            json!({"do": "name", "text": "{n:001} {name}"}),
            Act::Name {
                text: text("{n:001} {name}"),
            },
        ),
        (
            json!({
                "do": "replace", "find": "(\\d+)", "with": "$1_", "regex": true, "match_case": true,
                "first_only": true, "part": "whole",
            }),
            Act::Replace {
                find: text("(\\d+)"),
                with: text("$1_"),
                regex: true,
                match_case: true,
                first_only: true,
                part: Part::Whole,
            },
        ),
        (
            json!({
                "do": "number", "start": 1, "step": 2, "digits": 3, "between": "_", "place": "back", "at": 0,
                "per_folder": true,
            }),
            Act::Number {
                start: 1,
                step: 2,
                digits: 3,
                between: text("_"),
                place: Place::Back,
                per_folder: true,
            },
        ),
        (
            json!({"do": "insert", "text": "{modified:yyyy-MM-dd}_", "place": "front", "at": 0}),
            Act::Insert {
                text: text("{modified:yyyy-MM-dd}_"),
                place: Place::Front,
            },
        ),
        (
            json!({"do": "remove", "from": 2, "count": 4, "back": true}),
            Act::Remove {
                from: 2,
                count: 4,
                back: true,
            },
        ),
        (
            json!({"do": "case", "to": "title", "part": "stem"}),
            Act::Case {
                to: Letters::Title,
                part: Part::Stem,
            },
        ),
        (
            json!({"do": "extension", "to": "jpg"}),
            Act::Extension { to: text("jpg") },
        ),
        (
            json!({"do": "tidy", "spaces": true, "signs": false}),
            Act::Tidy {
                spaces: true,
                signs: false,
            },
        ),
        (json!({"do": "compose"}), Act::Compose),
    ]
}

#[test]
fn each_kind_of_rule_comes_back() {
    let (said, meant): (Vec<Value>, Vec<Act>) = all().into_iter().unzip();
    let meant: Vec<Rule> = meant.into_iter().map(Rule::new).collect();
    assert_eq!(rules(&json!(said)), Ok(meant));
    let at = json!([{"do": "insert", "text": "-", "place": "at", "at": 4}]);
    let meant = Act::Insert {
        text: "-".to_owned(),
        place: Place::At(4),
    };
    assert_eq!(rules(&at), Ok(vec![Rule::new(meant)]));
}

/// The form that is sent asks for what is read here, and for nothing else.
#[test]
fn the_form_has_every_kind_with_its_fields() {
    let schema: Value = serde_json::from_str(SHAPE.schema).expect("JSON");
    let kinds = schema
        .pointer("/properties/rules/items/anyOf")
        .and_then(Value::as_array);
    let kinds = kinds.expect("the kinds");
    assert_eq!(kinds.len(), all().len());
    for (kind, (said, _)) in kinds.iter().zip(all()) {
        let fields = kind["properties"].as_object().expect("the fields");
        assert_eq!(fields["do"]["enum"], json!([said["do"]]));
        let said: Vec<&String> = said.as_object().expect("an object").keys().collect();
        assert_eq!(fields.keys().collect::<Vec<_>>(), said);
        // Every choice of the form is one that is read.
        for (name, field) in fields.iter().filter(|(name, _)| *name != "do") {
            for choice in field["enum"].as_array().into_iter().flatten() {
                let all = all();
                let (one, _) = all
                    .iter()
                    .find(|(one, _)| one["do"] == fields["do"]["enum"][0])
                    .expect("it");
                assert!(
                    rules(&json!([with(one.clone(), name, choice.clone())])).is_ok(),
                    "{name}"
                );
            }
        }
    }
}

/// The words of the app know all that a template can have in it.
#[test]
fn every_variable_is_explained() {
    for variable in Variable::ALL {
        let word = variable.word();
        let is_there = [format!("{{{word}}}"), format!("{{{word}:")]
            .iter()
            .any(|written| WORDS.contains(written));
        assert!(is_there, "{word}");
    }
    for (said, _) in all() {
        let kind = format!("{{\"do\": {}", said["do"]);
        assert!(WORDS.contains(&kind), "{kind}");
    }
}

#[test]
fn an_unknown_field_refuses_all() {
    let good = json!({"do": "compose"});
    for (said, _) in all() {
        let odd = with(said.clone(), "why", json!("because"));
        assert_eq!(
            rules(&json!([good.clone(), odd])),
            Err(Trouble::Unusable),
            "{said}"
        );
        for key in said.as_object().expect("an object").keys() {
            let mut less = said.clone();
            less.as_object_mut().expect("an object").remove(key);
            assert_eq!(
                rules(&json!([good.clone(), less])),
                Err(Trouble::Unusable),
                "{said} {key}"
            );
        }
    }
    for odd in [
        json!([{"do": "delete", "text": "*"}]),
        json!([null]),
        json!(["compose"]),
        json!({"do": "compose"}),
        json!(null),
    ] {
        assert_eq!(rules(&odd), Err(Trouble::Unusable), "{odd}");
    }
    let more = json!({"rules": [], "note": "x"}).to_string();
    for odd in [
        more.as_str(),
        "",
        "[]",
        "{}",
        "I made these rules: {\"rules\": []}",
    ] {
        assert_eq!(read(odd, &NoVeil), Err(Trouble::Unusable), "{odd}");
    }
}

#[test]
fn a_rule_out_of_bounds_refuses_all() {
    let of = |kind: &str| -> Value {
        let all = all();
        all.iter()
            .find(|(said, _)| said["do"] == kind)
            .expect("the kind")
            .0
            .clone()
    };
    let is_fine = |kind: &str, key: &str, value: Value| {
        let mut rule = with(of(kind), key, value);
        if kind == "replace" {
            // Else what is wrong could be the pattern, which has to fit what is put in its place.
            rule = with(rule, "regex", json!(false));
        }
        match rules(&json!([{"do": "compose"}, rule])) {
            Ok(rules) => {
                assert_eq!(rules.len(), 2);
                true
            }
            Err(trouble) => {
                assert_eq!(trouble, Trouble::Unusable);
                false
            }
        }
    };
    for (kind, key, fine, odd) in [
        ("number", "digits", vec![1_i64, 20], vec![0_i64, 21, 300]),
        (
            "number",
            "start",
            vec![0, 999_999_999],
            vec![-1, 1_000_000_000, 1_000_000_000_000],
        ),
        (
            "number",
            "step",
            vec![0, 999_999_999],
            vec![-1, 1_000_000_000],
        ),
        ("number", "at", vec![0, 4_096], vec![-1, 4_097]),
        (
            "insert",
            "at",
            vec![0, 4_096],
            vec![-1, 4_097, 1_000_000_000_000],
        ),
        ("remove", "from", vec![1, 4_096], vec![0, -1, 4_097]),
        ("remove", "count", vec![0, 4_096], vec![-1, 4_097]),
    ] {
        for number in fine {
            assert!(is_fine(kind, key, json!(number)), "{kind} {key} {number}");
        }
        for number in odd {
            assert!(!is_fine(kind, key, json!(number)), "{kind} {key} {number}");
        }
    }
    for (kind, key) in [
        ("name", "text"),
        ("insert", "text"),
        ("number", "between"),
        ("replace", "find"),
        ("replace", "with"),
        ("extension", "to"),
    ] {
        assert!(is_fine(kind, key, json!("가".repeat(1_000))), "{kind}");
        assert!(!is_fine(kind, key, json!("가".repeat(1_001))), "{kind}");
        for odd in ["a\u{202e}b", "a\nb", "a\u{0}", "\u{200b}"] {
            assert!(!is_fine(kind, key, json!(odd)), "{kind}");
        }
    }
    let many = |count: usize| json!(vec![json!({"do": "compose"}); count]);
    assert_eq!(rules(&many(30)).map(|rules| rules.len()), Ok(30));
    assert_eq!(rules(&many(31)), Err(Trouble::Unusable));
}

#[test]
fn a_pattern_that_is_none_refuses_all() {
    let replace = |find: &str, with: &str| {
        json!({
            "do": "replace", "find": find, "with": with, "regex": true, "match_case": false, "first_only": false,
            "part": "stem",
        })
    };
    for odd in [
        replace("(", ""),
        replace("(?=x)", ""),
        replace("(a)\\1", ""),
        // More than a pattern may take, and a group that is not there.
        replace("((a{1000}){1000}){1000}", ""),
        replace("(a)", "$3"),
        json!({"do": "name", "text": "{nobody}"}),
        json!({"do": "name", "text": "{name"}),
        json!({"do": "insert", "text": "{taken:QQ}", "place": "front", "at": 0}),
    ] {
        assert_eq!(
            rules(&json!([{"do": "compose"}, odd])),
            Err(Trouble::Unusable),
            "{odd}"
        );
    }
    // One that others take very long for is no trouble for this kind.
    assert!(rules(&json!([replace("(a*)*b", "")])).is_ok());
}

#[test]
fn no_rules_is_empty() {
    assert_eq!(rules(&json!([])), Ok(Vec::new()));
}

#[test]
fn capitals_in_an_enum_do_not_matter() {
    let said = json!([
        {"do": "Case", "to": "Lower", "part": "Stem"},
        {"do": "Insert", "text": "AI ", "place": "Front", "at": 0},
        {"do": "extension", "to": ".JPG"},
    ]);
    let meant = [
        Act::Case {
            to: Letters::Lower,
            part: Part::Stem,
        },
        Act::Insert {
            text: "AI ".to_owned(),
            place: Place::Front,
        },
        // An ending is a text, and stays as it is but for a dot that the app puts there itself.
        Act::Extension {
            to: "JPG".to_owned(),
        },
    ];
    assert_eq!(rules(&said), Ok(meant.into_iter().map(Rule::new).collect()));
}

#[test]
fn a_token_it_does_not_know_refuses_all() {
    let veil = Hides::new(&["이바다"]);
    let insert = |text: &str| {
        let rule = json!({"do": "insert", "text": text, "place": "front", "at": 0});
        read(
            &json!({"rules": [{"do": "compose"}, rule]}).to_string(),
            &veil,
        )
    };
    let meant = Act::Insert {
        text: "이바다_".to_owned(),
        place: Place::Front,
    };
    assert_eq!(
        insert("학생1_"),
        Ok(vec![Rule::new(Act::Compose), Rule::new(meant)])
    );
    assert_eq!(insert("학생7_"), Err(Trouble::Unusable));
}

/// What was hidden is a text, also where it comes back into an expression: its brackets are no group.
#[test]
fn a_hidden_value_is_itself_in_a_pattern() {
    let veil = Hides::new(&["(02) 123-4567", "+82 10", "이바다"]);
    let rules = |find: &str, regex: bool| {
        let rule = json!({
            "do": "replace", "find": find, "with": "$1", "regex": regex, "match_case": true, "first_only": false,
            "part": "stem",
        });
        read(&json!({"rules": [rule]}).to_string(), &veil)
    };
    let found = |find: &str, regex: bool| match rules(find, regex).as_deref() {
        Ok(
            [
                Rule {
                    act: Act::Replace { find, .. },
                    ..
                },
            ],
        ) => Some(find.clone()),
        _ => None,
    };
    for (find, meant) in [
        ("학생1_(\\d+)", r"\(02\) 123-4567_(\d+)"),
        ("^학생2(.)", r"^\+82 10(.)"),
        ("\\b학생3(학생1)?", r"\b이바다(\(02\) 123-4567)?"),
        ("([0-9]+)", "([0-9]+)"),
    ] {
        assert_eq!(found(find, true).as_deref(), Some(meant), "{find}");
    }
    assert_eq!(found("학생1", false).as_deref(), Some("(02) 123-4567"));
    assert_eq!(rules("학생7(.)", true), Err(Trouble::Unusable));

    let made = Rules::new(&rules("학생1_(\\d+)", true).expect("a rule")).expect("a pattern");
    let item = Item {
        name: "(02) 123-4567_12.txt".as_ref(),
        is_dir: false,
        folder: 0,
        parent: "",
        modified: None,
        created: None,
        facts: None,
    };
    assert_eq!(
        made.apply([item], || false),
        [Outcome::New("12.txt".to_owned())]
    );
}

#[test]
fn what_is_no_answer_does_no_harm() {
    let (said, _): (Vec<Value>, Vec<Act>) = all().into_iter().unzip();
    let answer = json!({"rules": said}).to_string();
    let mut taken = 0;
    spoil(&answer, 20_000, |odd| {
        if let Ok(rules) = read(odd, &Hides::new(&["이바다"])) {
            taken += 1;
            assert!(Rules::new(&rules).is_ok() && rules.len() <= 30);
        }
    });
    assert!(taken > 0, "some of them are still an answer");
}
