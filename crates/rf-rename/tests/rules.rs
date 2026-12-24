//! What each rule makes of names, and what no list of rules does.

use std::ffi::OsStr;

use proptest::prelude::*;
use rf_core::{Facts, Moment};
use rf_rename::{
    Act, Item, LONGEST, Letters, Outcome, Part, Place, Problem, Rule, Rules, Variable, changed,
};
use rf_vfs::composed;

const TAKEN: Moment = Moment {
    year: 2026,
    month: 10,
    day: 22,
    hour: 9,
    minute: 5,
    second: 7,
};

fn item(name: &str) -> Item<'_> {
    Item {
        name: OsStr::new(name),
        is_dir: false,
        folder: 0,
        parent: "여행",
        modified: Some(TAKEN),
        created: None,
        facts: None,
    }
}

fn rules(acts: &[Act]) -> Rules {
    let rules: Vec<Rule> = acts.iter().cloned().map(Rule::new).collect();
    Rules::new(&rules).expect("rules that can be followed")
}

/// What `acts` make of `name`, which may be the name it has.
fn named(name: &str, acts: &[Act]) -> String {
    shown(name, &rules(acts).apply([item(name)], || false)[0])
}

fn shown(old: &str, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Same => old.to_owned(),
        Outcome::New(new) => new.clone(),
        other => format!("{other:?}"),
    }
}

fn name(text: &str) -> Act {
    Act::Name { text: text.into() }
}

fn replace(find: &str, with: &str) -> Act {
    Act::Replace {
        find: find.into(),
        with: with.into(),
        regex: false,
        match_case: false,
        first_only: false,
        part: Part::Stem,
    }
}

fn expression(find: &str, with: &str) -> Act {
    let mut act = replace(find, with);
    if let Act::Replace { regex, .. } = &mut act {
        *regex = true;
    }
    act
}

/// The same for the whole name, with its extension.
fn whole(find: &str, with: &str) -> Act {
    let mut act = expression(find, with);
    if let Act::Replace { part, .. } = &mut act {
        *part = Part::Whole;
    }
    act
}

fn insert(text: &str, place: Place) -> Act {
    Act::Insert {
        text: text.into(),
        place,
    }
}

fn remove(from: u32, count: u32, back: bool) -> Act {
    Act::Remove { from, count, back }
}

fn case(to: Letters, part: Part) -> Act {
    Act::Case { to, part }
}

fn extension(to: &str) -> Act {
    Act::Extension { to: to.into() }
}

#[test]
fn photos_get_the_day_they_were_taken_and_a_number() {
    let facts = Facts {
        taken: Some(TAKEN),
        ..Facts::default()
    };
    let photo = |name| Item {
        facts: Some(&facts),
        ..item(name)
    };
    let rules = rules(&[name("{taken:yyyy-MM-dd}_{n:001}")]);
    assert!(rules.reads_files());
    let photos = ["IMG_1.JPG", "IMG_2.heic"].map(photo);
    let new = rules.apply(photos, || false);
    assert_eq!(new[0], Outcome::New("2026-10-22_001.JPG".into()));
    assert_eq!(new[1], Outcome::New("2026-10-22_002.heic".into()));
}

#[test]
fn a_name_is_made_of_what_is_known_of_the_item() {
    let facts = Facts {
        size: Some((4000, 3000)),
        camera: Some("Canon EOS R5".into()),
        title: Some(" AC/DC: Live? ".into()),
        track: Some(7),
        ..Facts::default()
    };
    let one = Item {
        facts: Some(&facts),
        ..item("a.b.mp3")
    };
    for (text, expected) in [
        ("{name}-{ext}", "a.b-mp3.mp3"),
        ("{parent} {n:10+5}", "여행 10.mp3"),
        ("{modified:yy.M.d HHmm}", "26.10.22 0905.mp3"),
        (
            "{camera} {width}x{height:00000}",
            "Canon EOS R5 4000x03000.mp3",
        ),
        ("{track:01} {title}", "07 AC_DC_ Live_.mp3"),
        ("{{n}} {N}", "{n} 1.mp3"),
    ] {
        let new = rules(&[name(text)]).apply([one], || false);
        assert_eq!(new, [Outcome::New(expected.into())], "{text}");
    }
}

#[test]
fn an_item_without_the_value_keeps_its_name() {
    let of = |text: &str, facts: Option<&Facts>| {
        let one = Item {
            facts,
            ..item("a.txt")
        };
        rules(&[name(text)]).apply([one], || false).remove(0)
    };
    let nothing = Facts::default();
    assert_eq!(of("{taken}", None), Outcome::Reading);
    assert_eq!(
        of("{taken}", Some(&nothing)),
        Outcome::Lacks(Variable::Taken)
    );
    assert_eq!(of("{created}", None), Outcome::Lacks(Variable::Created));
    let blank = Facts {
        artist: Some("  ".into()),
        ..Facts::default()
    };
    assert_eq!(
        of("{artist}", Some(&blank)),
        Outcome::Lacks(Variable::Artist)
    );
}

#[test]
fn text_is_found_and_replaced() {
    for (old, find, with, expected) in [
        ("IMG_1.jpg", "img_", "여름 ", "여름 1.jpg"),
        ("a.a.a", "a", "b", "b.b.a"),
        ("a(1).txt", "(1)", "", "a.txt"),
        ("a.txt", "b", "c", "a.txt"),
        ("a.txt", "", "c", "a.txt"),
        // No group: the text is as it is.
        ("a.txt", "a", "$1", "$1.txt"),
        ("a.txt", "a", "{parent}{parent}", "여행여행.txt"),
    ] {
        assert_eq!(named(old, &[replace(find, with)]), expected, "{old} {find}");
    }
    let mut act = replace("A", "b");
    if let Act::Replace {
        match_case,
        first_only,
        part,
        ..
    } = &mut act
    {
        *match_case = true;
        *first_only = true;
        *part = Part::Whole;
    }
    assert_eq!(named("aAA.A", &[act]), "abA.A");
}

#[test]
fn an_expression_puts_its_groups_where_it_is_told() {
    for (old, find, with, expected) in [
        ("12-34.txt", r"(\d+)-(\d+)", "$2-$1", "34-12.txt"),
        ("12-34.txt", r"(\d+)-(\d+)", "$1_$2", "12_34.txt"),
        ("a1.txt", r"(\d)", "${1}0", "a10.txt"),
        ("a1.txt", r"\d", "$$$", "a$$.txt"),
        ("ab.txt", "(a)|(b)", "[$1$2]", "[a][b].txt"),
        ("ab.txt", "x*", "-", "-a-b-.txt"),
        // Nothing is looked for yet.
        ("ab.txt", "", "-", "ab.txt"),
    ] {
        assert_eq!(
            named(old, &[expression(find, with)]),
            expected,
            "{old} {find} {with}"
        );
    }
    // What stands in a value is no group.
    let facts = Facts {
        title: Some("$1".into()),
        ..Facts::default()
    };
    let song = Item {
        facts: Some(&facts),
        ..item("a.mp3")
    };
    let new = rules(&[expression("(a)", "{title}$1")]).apply([song], || false);
    assert_eq!(new, [Outcome::New("$1a.mp3".into())]);
}

#[test]
fn numbers_follow_the_order_of_the_list_and_may_begin_again_in_each_folder() {
    let number = |place, per_folder| Act::Number {
        start: 8,
        step: 2,
        digits: 2,
        between: "_".into(),
        place,
        per_folder,
    };
    let of = |act| {
        let items = [("a.x", 0), ("b.x", 1), ("c.x", 0)].map(|(name, folder)| Item {
            folder,
            ..item(name)
        });
        let new = rules(&[act]).apply(items, || false);
        new.iter().map(|new| shown("", new)).collect::<Vec<_>>()
    };
    assert_eq!(
        of(number(Place::Back, false)),
        ["a_08.x", "b_10.x", "c_12.x"]
    );
    assert_eq!(
        of(number(Place::Front, true)),
        ["08_a.x", "08_b.x", "10_c.x"]
    );
    assert_eq!(named("abc.x", &[number(Place::At(1), false)]), "a08bc.x");
}

#[test]
fn letters_are_put_in_and_taken_out() {
    assert_eq!(named("b.x", &[insert("a", Place::Front)]), "ab.x");
    assert_eq!(named("b.x", &[insert("c", Place::Back)]), "bc.x");
    assert_eq!(named("가나.x", &[insert("-", Place::At(1))]), "가-나.x");
    assert_eq!(named("가나.x", &[insert("-", Place::At(9))]), "가나-.x");
    assert_eq!(named("IMG_1.jpg", &[remove(1, 4, false)]), "1.jpg");
    assert_eq!(named("IMG_1.jpg", &[remove(1, 2, true)]), "IMG.jpg");
    assert_eq!(named("IMG_1.jpg", &[remove(2, 1, true)]), "IMG1.jpg");
    assert_eq!(named("IMG_1.jpg", &[remove(9, 4, false)]), "IMG_1.jpg");
    // All of it: what is left is no name.
    let all = [remove(1, u32::MAX, false)];
    let bare = Outcome::Bare(".jpg".to_owned());
    assert_eq!(rules(&all).apply([item("ab.jpg")], || false), [bare]);
    assert_eq!(named("ab", &all), "");
    // The whole name written so is meant.
    assert_eq!(named("dot.bashrc", &[whole("^dot", "")]), ".bashrc");
}

#[test]
fn letters_are_written_large_or_small() {
    let old = "hello wORLD.TXT";
    for (to, part, expected) in [
        (Letters::Title, Part::Stem, "Hello World.TXT"),
        (Letters::Sentence, Part::Stem, "Hello world.TXT"),
        (Letters::Lower, Part::Extension, "hello wORLD.txt"),
        (Letters::Upper, Part::Whole, "HELLO WORLD.TXT"),
    ] {
        assert_eq!(named(old, &[case(to, part)]), expected);
    }
}

#[test]
fn files_get_an_extension_and_folders_none() {
    assert_eq!(named("a.JPEG", &[extension("jpg")]), "a.jpg");
    assert_eq!(named("a.JPEG", &[extension(" .jpg")]), "a.jpg");
    assert_eq!(named("a.tar.gz", &[extension("")]), "a.tar");
    assert_eq!(named("a", &[extension("txt")]), "a.txt");
    assert_eq!(named(".gitignore", &[extension("jpeg")]), ".gitignore.jpeg");
    let folder = Item {
        is_dir: true,
        ..item("v1.2")
    };
    let of = |act| rules(&[act]).apply([folder], || false).remove(0);
    assert_eq!(of(extension("txt")), Outcome::Same);
    assert_eq!(of(insert("!", Place::Back)), Outcome::New("v1.2!".into()));
}

#[test]
fn names_are_tidied() {
    let tidy = |spaces, signs| Act::Tidy { spaces, signs };
    assert_eq!(
        named("  a \u{3000} b .txt", &[tidy(true, false)]),
        "a b.txt"
    );
    assert_eq!(named("a: \"b\"?.txt", &[tidy(false, true)]), "a_ _b__.txt");
    assert_eq!(named("a\u{200b}b. .", &[tidy(false, true)]), "ab");
    assert_eq!(named("a.b", &[tidy(false, false)]), "a.b");
    // Nothing that ends in a dot or a space is left, whatever stood behind it.
    assert_eq!(named("a. ", &[tidy(true, false)]), "a");
    assert_eq!(named("a.\u{200b}", &[tidy(true, true)]), "a");
    assert_eq!(named("a.txt ", &[tidy(false, true)]), "a.txt");
    assert_eq!(named("a .\u{200b} ", &[tidy(false, true)]), "a");
    // What is the extension then is that for the next rule as well.
    let next = [tidy(true, true), extension("jpg")];
    assert_eq!(named("a.txt. ", &next), "a.jpg");
    assert_eq!(named("a.txt.", &next), "a.jpg");
    assert_eq!(named("a.b c", &[tidy(true, true)]), "a.b c");
}

#[test]
fn split_letters_are_read_as_one_and_joined_with_what_changes() {
    let split = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt";
    assert_eq!(named(split, &[replace("한", "큰")]), "큰글.txt");
    assert_eq!(named(split, &[insert("-", Place::At(1))]), "한-글.txt");
    assert_eq!(named(split, &[replace("x", "y")]), split);
    assert_eq!(named(split, &[Act::Compose]), "한글.txt");
    // The text that is looked for may be split as well.
    assert_eq!(
        named("한글.txt", &[replace("\u{1112}\u{1161}\u{11ab}", "큰")]),
        "큰글.txt"
    );
    // So may be what one rule puts in, which the next one finds, and counts as one letter.
    let split = "\u{1112}\u{1161}\u{11ab}";
    for put in [
        name(split),
        insert(split, Place::Front),
        replace("a", split),
        Act::Number {
            start: 1,
            step: 1,
            digits: 1,
            between: split.to_owned(),
            place: Place::Back,
            per_folder: false,
        },
    ] {
        let new = named("a", &[put.clone(), replace("한", "큰")]);
        assert!(new.contains('큰'), "{put:?}: {new}");
    }
    let next = [name(split), insert("-", Place::At(1))];
    assert_eq!(named("a", &next), "한-");
    assert_eq!(named("a", &[extension(split)]), "a.한");
}

#[test]
fn rules_follow_one_another_and_those_that_are_off_do_nothing() {
    let mut list: Vec<Rule> = [
        replace("img", "여름"),
        insert("!", Place::Back),
        extension("jpg"),
        name("{when}"),
    ]
    .map(Rule::new)
    .into();
    let problem = (3, Problem::UnknownVariable("when".into()));
    assert_eq!(Rules::new(&list).unwrap_err(), [problem]);
    list[3].on = false;
    list[1].on = false;
    let new = Rules::new(&list)
        .unwrap()
        .apply([item("IMG.jpeg")], || false);
    assert_eq!(new, [Outcome::New("여름.jpg".into())]);
    // The extension that an item has at the start is no longer the one a later rule sees.
    assert_eq!(named("a.b", &[extension("b.c"), extension("d")]), "a.d");
}

#[test]
fn a_rule_that_cannot_be_followed_says_why() {
    let problem = |act| Rules::new(&[Rule::new(act)]).unwrap_err().remove(0).1;
    assert_eq!(problem(expression("(", "")), Problem::BadPattern);
    assert_eq!(problem(expression("(a)", "$2")), Problem::NoGroup(2));
    assert_eq!(
        problem(expression(r"(\w{900}){90}", "")),
        Problem::TooComplex
    );
    assert_eq!(problem(insert("{", Place::Back)), Problem::OpenBrace);
    assert_eq!(problem(replace(&"a".repeat(1_001), "")), Problem::TooLong);
}

#[test]
fn a_name_that_grows_without_end_is_stopped() {
    let long = "a".repeat(1_000);
    let grown = rules(&[expression("x*", &long)]).apply([item(&"b".repeat(200))], || false);
    assert_eq!(grown, [Outcome::TooLong]);
    let twice = vec![insert("{name}{name}", Place::Back); 8];
    let grown = rules(&twice).apply([item(&"b".repeat(255))], || false);
    assert_eq!(grown, [Outcome::TooLong]);
}

#[cfg(unix)]
#[test]
fn a_name_that_is_no_text_stays() {
    use std::os::unix::ffi::OsStrExt as _;
    let odd = Item {
        name: OsStr::from_bytes(b"a\xff.txt"),
        ..item("")
    };
    let new = rules(&[name("b")]).apply([odd], || false);
    assert_eq!(new, [Outcome::NotText]);
}

#[test]
fn rules_are_kept_as_they_are() {
    #[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Kept {
        rules: Vec<Rule>,
    }
    let kept = Kept {
        rules: [
            name("{n}"),
            expression("a", "$0"),
            Act::Number {
                start: 1,
                step: 1,
                digits: 3,
                between: " ".into(),
                place: Place::At(2),
                per_folder: true,
            },
            insert("a", Place::Front),
            remove(1, 2, true),
            case(Letters::Title, Part::Whole),
            extension("jpg"),
            Act::Tidy {
                spaces: true,
                signs: false,
            },
            Act::Compose,
        ]
        .map(Rule::new)
        .into(),
    };
    let text = toml::to_string(&kept).unwrap();
    assert!(text.contains("do = \"number\""), "{text}");
    assert_eq!(toml::from_str::<Kept>(&text).unwrap(), kept);
}

fn an_act() -> impl Strategy<Value = Act> {
    let text = r"[a-c가각_ .$\{\}n1\(\)\u{1100}\u{1161}\u{11a8}]{0,6}";
    let part = prop_oneof![Just(Part::Stem), Just(Part::Extension), Just(Part::Whole)];
    let place = prop_oneof![
        Just(Place::Front),
        Just(Place::Back),
        (0..5_u32).prop_map(Place::At)
    ];
    let letters = prop_oneof![
        Just(Letters::Lower),
        Just(Letters::Upper),
        Just(Letters::Title),
        Just(Letters::Sentence)
    ];
    prop_oneof![
        text.prop_map(|text| Act::Name { text }),
        (text, text, any::<[bool; 3]>(), part.clone()).prop_map(|(find, with, is, part)| {
            Act::Replace {
                find,
                with,
                regex: is[0],
                match_case: is[1],
                first_only: is[2],
                part,
            }
        }),
        (any::<u32>(), any::<u32>(), 0..25_u8, text, place.clone()).prop_map(
            |(start, step, digits, between, place)| Act::Number {
                start,
                step,
                digits,
                between,
                place,
                per_folder: false,
            }
        ),
        (text, place).prop_map(|(text, place)| Act::Insert { text, place }),
        (0..6_u32, 0..6_u32, any::<bool>()).prop_map(|(from, count, back)| Act::Remove {
            from,
            count,
            back
        }),
        (letters, part).prop_map(|(to, part)| Act::Case { to, part }),
        text.prop_map(|to| Act::Extension { to }),
        any::<[bool; 2]>().prop_map(|[spaces, signs]| Act::Tidy { spaces, signs }),
        Just(Act::Compose),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn any_rules_end_with_a_name_whose_letters_are_joined(
        old in r"[a-cA가각_ .\u{1100}\u{1161}\u{11a8}\u{301}\u{1f468}\u{200d}]{1,9}",
        acts in prop::collection::vec(an_act(), 0..5),
        is_dir in any::<bool>(),
    ) {
        let acts: Vec<Rule> = acts.into_iter().map(Rule::new).collect();
        let rules = match Rules::new(&acts) {
            Ok(rules) => rules,
            Err(problems) => {
                prop_assert!(problems.iter().all(|(at, _)| *at < acts.len()));
                return Ok(());
            }
        };
        let one = Item { is_dir, ..item(&old) };
        let new = rules.apply([one], || false).remove(0);
        if let Outcome::New(new) = &new {
            prop_assert_ne!(new, &old);
            prop_assert_eq!(composed(OsStr::new(new)), None);
            prop_assert!(new.len() <= 2 * LONGEST);
            let (was, is) = changed(&old, new);
            prop_assert_eq!(&old[..was.start], &new[..is.start]);
            prop_assert_eq!(&old[was.end..], &new[is.end..]);
        }
    }
}
