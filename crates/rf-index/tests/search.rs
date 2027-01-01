//! Looking for names, and the lock that it shares with who changes them.

mod common;

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use common::*;
use proptest::prelude::*;
use rf_index::{AnyOf, Ask, Found, Index, Item, ItemKind, Order, Part, Store, folded};
use rf_vfs::CancelToken;

#[test]
fn a_decomposed_name_is_found_by_its_composed_text() {
    let name = decomposed("보고서.hwpx");
    assert_ne!(name, "보고서.hwpx");
    let index = index(store(&[name.as_str()]));
    for text in ["보고서", "고", decomposed("보고서").as_str()] {
        let found = index
            .search(&words(&[text]), Order::Best, 9, &CancelToken::new())
            .unwrap();
        // It shows as the disk has it.
        assert_eq!(found.hits[0].item.name.to_str(), Some(name.as_str()));
        assert_eq!(found.hits[0].path, at(&name));
    }
}

#[test]
fn capitals_do_not_matter_and_the_name_shows_as_written() {
    let names = ["Report.TXT", "ÜBER.txt", "ΟΔΟΣ 1.txt", "İstanbul.jpg"];
    for (word, name) in [
        ("report.txt", names[0]),
        ("REPORT", names[0]),
        ("über", names[1]),
        // The last letter of a word has a small one of its own, and is still that letter.
        ("οδοσ", names[2]),
        ("ΟΔΟΣ", names[2]),
        ("istanbul", ""),
        ("İSTANBUL", names[3]),
        ("i\u{307}stan", names[3]),
    ] {
        let expected: Vec<&str> = [name].into_iter().filter(|name| !name.is_empty()).collect();
        assert_eq!(found(store(&names), &words(&[word])), expected, "{word}");
    }
}

#[test]
fn a_word_does_not_match_across_two_names() {
    let mut names = store(&["ab"]);
    for name in ["cd", "ab"] {
        put(&mut names, name);
    }
    for word in ["bc", "ba", "b\0c", "\0"] {
        assert!(
            found(names.packed(), &words(&[word])).is_empty(),
            "{word:?}"
        );
    }
    assert_eq!(found(names, &words(&["cd"])), ["cd"]);
}

#[test]
fn words_are_joined_by_and() {
    let store = || {
        store(&[
            "2026 보고서.hwp",
            "보고서.hwp",
            "2026.txt",
            "보고 2026 서.hwp",
        ])
    };
    assert_eq!(
        found(store(), &words(&["보고서", "2026"])),
        ["2026 보고서.hwp"]
    );
    assert_eq!(found(store(), &words(&["보고서 2026"])), [""; 0]);
    // One of several words is enough in a group.
    let ask = Ask {
        all: vec![
            either(vec![Part::Has("보고서".into()), Part::Has("txt".into())]),
            has("2026"),
        ],
        ..Ask::default()
    };
    assert_eq!(found(store(), &ask), ["2026 보고서.hwp", "2026.txt"]);
}

#[test]
fn not_leaves_out() {
    let store = || store(&["a.txt", "a 사본.txt", "b.txt"]);
    let ask = Ask {
        all: vec![not(has("사본")), has("a")],
        ..Ask::default()
    };
    assert_eq!(found(store(), &ask), ["a.txt"]);
    let ask = Ask {
        all: vec![not(either(vec![
            Part::Has("사본".into()),
            Part::Has("b".into()),
        ]))],
        ..Ask::default()
    };
    assert_eq!(found(store(), &ask), ["a.txt"]);
}

#[test]
fn a_pattern_is_the_whole_of_a_name() {
    let like = |text: &str| Ask {
        all: vec![either(vec![Part::Like(
            text.split('*').map(folded).collect(),
        )])],
        ..Ask::default()
    };
    let names = [
        "a.hwp",
        "a.hwpx",
        "가나다.hwp",
        "가다.hwp",
        "가나가나다.hwp",
    ];
    for (pattern, expected) in [
        (
            "*.hwp",
            vec!["a.hwp", "가나가나다.hwp", "가나다.hwp", "가다.hwp"],
        ),
        ("가*다*", vec!["가나가나다.hwp", "가나다.hwp", "가다.hwp"]),
        ("가?다.hwp", vec!["가나다.hwp"]),
        ("가*?다.hwp", vec!["가나가나다.hwp", "가나다.hwp"]),
        ("*나?.hwp", vec!["가나가나다.hwp", "가나다.hwp"]),
        ("?.hwp", vec!["a.hwp"]),
        ("a.hwp", vec!["a.hwp"]),
        ("*가나다*", vec!["가나가나다.hwp", "가나다.hwp"]),
        ("a*a.hwp", vec![]),
        (
            "*",
            vec![
                "a.hwp",
                "a.hwpx",
                "가나가나다.hwp",
                "가나다.hwp",
                "가다.hwp",
            ],
        ),
        ("", vec![]),
    ] {
        assert_eq!(found(store(&names), &like(pattern)), expected, "{pattern}");
    }
}

#[test]
fn a_word_in_the_path_matches_the_folder_above() {
    let store = || store(&["수업 자료/1학기/시험.hwp", "시험.hwp", "자료.txt"]);
    let asked = |parts: Vec<AnyOf>| {
        let ask = Ask {
            all: parts,
            ..Ask::default()
        };
        found(store(), &ask)
    };
    assert_eq!(
        asked(vec![in_path("자료"), has("시험")]),
        ["수업 자료/1학기/시험.hwp"]
    );
    // The names of the items themselves are in their paths.
    assert_eq!(
        asked(vec![in_path("자료")]),
        [
            "수업 자료",
            "자료.txt",
            "수업 자료/1학기",
            "수업 자료/1학기/시험.hwp"
        ]
    );
    assert_eq!(asked(vec![not(in_path("자료"))]), ["시험.hwp"]);
    assert_eq!(
        asked(vec![in_path("학기"), in_path("수업"), in_path("시험")]),
        ["수업 자료/1학기/시험.hwp"]
    );
    // And so are those of the top folder.
    assert_eq!(asked(vec![in_path("top"), has("txt")]), ["자료.txt"]);
}

#[test]
fn many_words_of_the_path_are_told_apart() {
    let names: Vec<String> = (0..40).map(|at| format!("word{at:02}")).collect();
    let deep = format!("{}/a.txt", names.join("/"));
    let store = store(&[deep.as_str(), "b.txt"]);
    let mut ask = Ask {
        all: names.iter().map(|name| in_path(name)).collect(),
        ..Ask::default()
    };
    let index = index(store);
    assert_eq!(found_in(&index, &ask, Order::Path).len(), 2);
    ask.all.push(in_path("word40"));
    assert_eq!(found_in(&index, &ask, Order::Path), [""; 0]);
}

/// What the folders decide takes memory for each item and each word: a list of paths that was pasted must
/// not take all there is.
#[test]
fn what_is_too_many_words_of_the_path_is_looked_for_in_the_name_alone() {
    let names: Vec<String> = (0..70).map(|at| format!("word{at:02}")).collect();
    let store = store(&[&format!("{}/a.txt", names.join("/"))]);
    let index = index(store);
    let ask = |words: Vec<AnyOf>| Ask {
        all: words,
        ..Ask::default()
    };
    let most: Vec<AnyOf> = names[..61].iter().map(|name| in_path(name)).collect();
    // The folder of the last one, the nine below it, and the file.
    assert_eq!(
        found_in(&index, &ask(most.clone()), Order::Path).len(),
        1 + 9 + 1
    );
    let and = |more: &str| ask([most.clone(), vec![in_path(more)]].concat());
    let found = |more: &str| found_in(&index, &and(more), Order::Path).len();
    assert_eq!((found("word00"), found("word65"), found("a.t")), (0, 1, 1));
    // No name has a slash in it.
    assert_eq!(found("word69/a.txt"), 0);
}

#[test]
fn a_word_with_a_slash_matches_across_a_folder_and_its_item() {
    let names = [
        "my docs/report.txt",
        "docs/old/report.txt",
        "docs/a report.txt",
        "report",
    ];
    for (word, expected) in [
        ("docs/re", vec!["my docs/report.txt"]),
        (
            "docs/",
            vec![
                "docs/a report.txt",
                "docs/old",
                "docs/old/report.txt",
                "my docs/report.txt",
            ],
        ),
        ("docs/old/rep", vec!["docs/old/report.txt"]),
        ("docs//old/rep", vec!["docs/old/report.txt"]),
        ("docs/ol/rep", vec![]),
        (
            "/report",
            vec!["report", "docs/old/report.txt", "my docs/report.txt"],
        ),
        (
            "top/docs",
            vec![
                "docs",
                "docs/a report.txt",
                "docs/old",
                "docs/old/report.txt",
            ],
        ),
        (
            "docs/*.txt",
            vec!["docs/a report.txt", "my docs/report.txt"],
        ),
        ("docs/*/r", vec!["docs/old/report.txt"]),
        ("d?cs/old/*", vec!["docs/old/report.txt"]),
    ] {
        let ask = Ask {
            all: vec![in_path(word)],
            ..Ask::default()
        };
        assert_eq!(found(store(&names), &ask), expected, "{word}");
    }
}

#[test]
fn hidden_items_and_all_below_a_hidden_folder_stay_out_until_asked() {
    let mut store = store(&["a.txt"]);
    put_item(&mut store, "b.txt", hidden);
    put_item(&mut store, "cache/", hidden);
    put(&mut store, "cache/deep/a.txt");
    let mut ask = words(&["txt"]);
    assert_eq!(found(store.packed(), &ask), ["a.txt"]);
    ask.hidden = true;
    assert_eq!(found(store, &ask), ["a.txt", "b.txt", "cache/deep/a.txt"]);
}

#[test]
fn the_best_come_first() {
    let mut store = Store::new(root());
    for (name, changed) in [
        ("old 보고서x.txt", 1),
        ("중간보고서.hwp", 9),
        ("보고서 2.hwp", 2),
        ("보고서.final.hwp", 3),
        ("보고서.hwp", 1),
        ("중간 보고서.hwp", 4),
        ("중간-보고서.hwp", 5),
        ("보고서", 0),
        ("보고서2.hwp", 7),
    ] {
        put_item(&mut store, name, |item| Item {
            modified: Some(day(changed)),
            ..item
        });
    }
    let order = [
        "보고서.hwp",
        "보고서",
        "보고서2.hwp",
        "보고서.final.hwp",
        "보고서 2.hwp",
        "중간-보고서.hwp",
        "중간 보고서.hwp",
        "old 보고서x.txt",
        "중간보고서.hwp",
    ];
    let index = index(store);
    assert_eq!(found_in(&index, &words(&["보고서"]), Order::Best), order);
    for most in 0..=order.len() {
        let found = index
            .search(&words(&["보고서"]), Order::Best, most, &CancelToken::new())
            .unwrap();
        assert_eq!(found.total, order.len());
        let names: Vec<_> = found.hits.iter().map(|hit| shown(&hit.path)).collect();
        assert_eq!(names, order[..most]);
    }
    // Each of two words counts.
    let asked = found_in(&index, &words(&["2", "보고서"]), Order::Best);
    assert_eq!(asked, ["보고서 2.hwp", "보고서2.hwp"]);
    // One of a group may match better than the others.
    let ask = Ask {
        all: vec![either(vec![
            Part::Has("중간보".into()),
            Part::Has("고서".into()),
        ])],
        ..Ask::default()
    };
    assert_eq!(found_in(&index, &ask, Order::Best)[0], "중간보고서.hwp");
}

#[test]
fn a_word_begins_after_a_letter_of_none() {
    for (name, better) in [
        ("x보고", false),
        ("가보고", false),
        ("x 보고", true),
        ("…보고", true),
    ] {
        let store = store(&[name, "xx (보고"]);
        let mut names = found_in(&index(store), &words(&["보고"]), Order::Best);
        names.truncate(1);
        // Both are of no day: the one that was written first comes first among alike ones.
        assert_eq!(names[0] == name, better, "{name}");
    }
}

#[test]
fn the_first_by_their_paths() {
    let (one, other) = (root().join("one"), root().join("other"));
    let index = Index::new();
    for root in [&other, &one] {
        let mut store = Store::new(root.clone());
        for name in ["b", "a 1", "a"] {
            let folder = store.put(store.root_id(), folder(name)).unwrap();
            for name in ["Y", "x", "z"] {
                store.put(folder, file(name)).unwrap();
            }
        }
        index.add(store);
    }
    let files = Ask {
        not_kinds: vec![ItemKind::Folder],
        ..Ask::default()
    };
    let paths: Vec<PathBuf> = [&one, &other]
        .iter()
        .flat_map(|root| ["a", "a 1", "b"].map(|name| root.join(name)))
        .flat_map(|folder| ["x", "Y", "z"].map(|name| folder.join(name)))
        .collect();
    for most in 0..=paths.len() {
        let found = index
            .search(&files, Order::Path, most, &CancelToken::new())
            .unwrap();
        assert_eq!(found.total, paths.len());
        let first: Vec<_> = found.hits.into_iter().map(|hit| hit.path).collect();
        assert_eq!(first, paths[..most]);
    }
}

#[test]
fn a_kind_and_an_extension_that_exclude_each_other_find_nothing() {
    let store = || store(&["a.hwp", "b.JPG", "c.hwp/", "hwp", ".hwp", "d.tar.gz", "e."]);
    let asked = |extensions: &[&[&str]], not_kinds: &[ItemKind]| {
        let ask = Ask {
            extensions: extensions
                .iter()
                .map(|group| group.iter().map(|&one| one.to_owned()).collect())
                .collect(),
            not_kinds: not_kinds.to_vec(),
            ..Ask::default()
        };
        found(store(), &ask)
    };
    assert_eq!(asked(&[&["hwp", "jpg"]], &[]), ["a.hwp", "b.JPG"]);
    assert_eq!(asked(&[&["gz"]], &[]), ["d.tar.gz"]);
    assert_eq!(asked(&[&["hwp", "jpg"], &["jpg", "png"]], &[]), ["b.JPG"]);
    let nothing = [""; 0];
    assert_eq!(asked(&[&["hwp"], &["jpg"]], &[]), nothing);
    assert_eq!(asked(&[&["hwp"], &[]], &[]), nothing);
    assert_eq!(asked(&[&[]], &[]), nothing);
    assert_eq!(asked(&[&[""]], &[]), nothing);
    assert_eq!(asked(&[&["hwp"]], &[ItemKind::File]), nothing);
    assert_eq!(asked(&[], &[ItemKind::File]), ["c.hwp"]);
    let all = [ItemKind::File, ItemKind::Folder, ItemKind::Link];
    assert_eq!(asked(&[], &all), nothing);
}

#[test]
fn the_day_it_was_made_is_asked_as_such() {
    let mut store = Store::new(root());
    for (name, modified, created) in [
        ("old", Some(day(1)), Some(day(1))),
        ("copied", Some(day(1)), Some(day(5))),
        ("changed", Some(day(5)), Some(day(1))),
        ("unknown", None, None),
    ] {
        put_item(&mut store, name, |item| Item {
            modified,
            created,
            ..item
        });
    }
    let index = index(store);
    let asked = |modified, created| {
        let ask = Ask {
            modified,
            created,
            ..Ask::default()
        };
        found_in(&index, &ask, Order::Path)
    };
    let no = (None, None);
    assert_eq!(asked(no, (Some(day(5)), None)), ["copied"]);
    assert_eq!(asked((Some(day(5)), None), no), ["changed"]);
    // From the first moment on, and before the last.
    assert_eq!(asked((Some(day(1)), Some(day(5))), no), ["copied", "old"]);
    assert_eq!(asked((None, Some(day(1))), no), [""; 0]);
    assert_eq!(asked((Some(day(5)), Some(day(1))), no), [""; 0]);
    assert_eq!(asked(no, no).len(), 4);
}

#[test]
fn only_a_file_has_a_size() {
    let mut store = store(&["folder/"]);
    for (name, size) in [("none", 0), ("small", 10), ("big", 1 << 33)] {
        put_item(&mut store, name, |item| Item { size, ..item });
    }
    let index = index(store);
    let asked = |least, most| {
        let ask = Ask {
            size: (least, most),
            ..Ask::default()
        };
        found_in(&index, &ask, Order::Path)
    };
    assert_eq!(asked(Some(0), None), ["big", "none", "small"]);
    assert_eq!(asked(None, Some(10)), ["none", "small"]);
    assert_eq!(asked(Some(10), Some(10)), ["small"]);
    assert_eq!(asked(Some(11), None), ["big"]);
    assert_eq!(asked(Some(11), Some(10)), [""; 0]);
}

#[test]
fn a_test_of_the_name_as_it_is_written_counts_too() {
    let name = decomposed("가") + "X";
    let store = store(&[name.as_str(), "x"]);
    let wanted = OsString::from(&name);
    let ask = Ask {
        also: Some(Arc::new(move |name: &OsStr| name == wanted)),
        ..words(&["x"])
    };
    assert!(!ask.is_empty());
    assert_eq!(found(store, &ask), [name]);
}

#[test]
fn nothing_asked_is_every_item_that_is_not_hidden() {
    let mut store = store(&["a/b"]);
    put_item(&mut store, "c", hidden);
    assert!(Ask::default().is_empty());
    let hidden_too = Ask {
        hidden: true,
        ..Ask::default()
    };
    assert!(hidden_too.is_empty());
    assert!(!words(&["a"]).is_empty());
    assert_eq!(found(store.packed(), &Ask::default()), ["a", "a/b"]);
    // A word without a letter is in every name, and a group of none matches nothing.
    assert_eq!(found(store.packed(), &words(&[""])), ["a", "a/b"]);
    let none = Ask {
        all: vec![either(vec![])],
        ..Ask::default()
    };
    assert_eq!(found(store, &none), [""; 0]);
    assert_eq!(
        Index::new().search(&Ask::default(), Order::Best, 9, &CancelToken::new()),
        Some(Found::default())
    );
}

#[test]
fn a_cancelled_search_gives_none() {
    let mut store = Store::new(root());
    let many = (0..40_000).map(|at| file(&format!("a{at}"))).collect();
    store.set_folder(store.root_id(), many);
    let index = index(store);
    for order in [Order::Best, Order::Path] {
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(index.search(&words(&["a"]), order, 9, &cancel), None);
        // In the middle of it: no more than what is looked at in one go comes after that.
        let (cancel, asked) = (CancelToken::new(), Arc::new(AtomicUsize::new(0)));
        let (stop, count) = (cancel.clone(), Arc::clone(&asked));
        let ask = Ask {
            also: Some(Arc::new(move |_: &OsStr| {
                stop.cancel();
                count.fetch_add(1, Ordering::Relaxed);
                true
            })),
            ..Ask::default()
        };
        assert_eq!(index.search(&ask, order, 9, &cancel), None);
        assert!(asked.load(Ordering::Relaxed) <= 8_192);
    }
}

/// What is in the folder before and after is found by every search, whenever it comes while another thread
/// writes.
#[test]
fn a_search_goes_on_while_a_big_folder_is_written() {
    let mut store = store(&["big/always.txt", "moved/always.txt"]);
    let big = store.find(&at("big")).unwrap();
    store.set_folder(big, vec![file("always.txt")]);
    let index = Index::new();
    let id = index.add(store);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            for turn in 0..30 {
                let some = (0..5_000).map(|at| file(&format!("{turn} {at}.txt")));
                let items = some.chain([file("always.txt")]).collect();
                index.set_folder(id, big, items).unwrap();
            }
            done.store(true, Ordering::Relaxed);
        });
        let mut searches = 0;
        while !done.load(Ordering::Relaxed) || searches < 20 {
            let asked = |word, most| {
                index
                    .search(&words(&[word]), Order::Best, most, &CancelToken::new())
                    .unwrap()
            };
            assert_eq!(asked("always", 10).total, 2);
            // The others may be gone by the time that they are to be told.
            let all = asked("txt", 10);
            assert!(all.total >= 2 && all.hits.len() <= all.total.min(10));
            searches += 1;
        }
    });
    let count = index.read(id, Store::len).unwrap();
    let all = index
        .search(&Ask::default(), Order::Best, 0, &CancelToken::new())
        .unwrap();
    assert_eq!(all.total, count);
}

/// A search that looks at a store while another one is put in its place answers from the one it looks at.
#[test]
fn a_search_is_through_with_the_store_it_began_with() {
    let names: Vec<String> = (0..20_000).map(|at| format!("a{at}")).collect();
    let mut old = Store::new(root());
    old.set_folder(old.root_id(), names.iter().map(|name| file(name)).collect());
    let index = Arc::new(Index::new());
    let id = index.add(old);
    let (also, swapped) = (Arc::clone(&index), AtomicBool::new(false));
    let ask = Ask {
        also: Some(Arc::new(move |_: &OsStr| {
            if !swapped.swap(true, Ordering::Relaxed) {
                also.swap(id, store(&["b"]));
            }
            true
        })),
        ..Ask::default()
    };
    let found = index
        .search(&ask, Order::Best, 20_000, &CancelToken::new())
        .unwrap();
    assert_eq!(found.total, 20_000);
    assert!(
        found
            .hits
            .iter()
            .all(|hit| shown(&hit.path).starts_with('a'))
    );
    assert_eq!(found_in(&index, &Ask::default(), Order::Best), ["b"]);
}

#[test]
fn after_clear_nothing_is_found_and_no_change_is_taken() {
    let index = Index::new();
    let id = index.add(store(&["a.txt", "docs/b.txt"]));
    let docs = index
        .read(id, |store| store.find(&at("docs")).unwrap())
        .unwrap();
    index.clear();
    assert_eq!(
        index.search(&Ask::default(), Order::Best, 9, &CancelToken::new()),
        Some(Found::default())
    );
    assert_eq!(index.read(id, Store::len), None);
    assert_eq!(index.change(id, |store| store.remove(docs)), None);
    assert_eq!(index.set_folder(id, docs, vec![file("c")]), None);
    index.swap(id, store(&["late"]));
    let late = index.add(store(&["late"]));
    assert_eq!(index.read(late, Store::len), None);
    assert_eq!(found_in(&index, &Ask::default(), Order::Path), [""; 0]);
}

#[test]
fn all_stores_are_looked_in_and_each_is_changed_alone() {
    let index = Index::new();
    let mut other = Store::new(root().with_file_name("other"));
    other
        .put(
            other.root_id(),
            Item {
                modified: Some(day(9)),
                ..file("a 2")
            },
        )
        .unwrap();
    let (one, two) = (index.add(store(&["a 1", "b"])), index.add(other));
    let asked = || {
        index
            .search(&words(&["a"]), Order::Best, 1, &CancelToken::new())
            .unwrap()
    };
    assert_eq!(asked().total, 2);
    assert_eq!(asked().hits[0].item.name, "a 2");
    let gone = index
        .change(two, |store| {
            let id = store
                .find(&root().with_file_name("other").join("a 2"))
                .unwrap();
            store.remove(id);
        })
        .is_some();
    assert!(gone);
    assert_eq!(
        (asked().total, shown(&asked().hits[0].path)),
        (1, "a 1".into())
    );
    let new = index.set_folder(one, store(&[]).root_id(), vec![folder("a"), file("c")]);
    assert_eq!(new.map(|new| new.len()), Some(1));
    assert_eq!(found_in(&index, &Ask::default(), Order::Path), ["a", "c"]);
}

// ---- Against a plain filter -----------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Plain {
    names: Vec<String>,
    item: Item,
    veiled: bool,
}

fn plain_part(part: &Part, plain: &Plain) -> bool {
    let name = folded(plain.names.last().unwrap());
    match part {
        Part::Has(word) => name.contains(word.as_str()),
        Part::Like(parts) => {
            // Each way to cut the name, one after the other.
            fn fits(name: &[char], parts: &[String]) -> bool {
                let (part, rest) = parts.split_first().unwrap();
                let part: Vec<char> = part.chars().collect();
                let begins = name.len() >= part.len()
                    && name.iter().zip(&part).all(|(a, b)| *b == '?' || a == b);
                if !begins {
                    return false;
                }
                let name = &name[part.len()..];
                if rest.is_empty() {
                    name.is_empty()
                } else {
                    (0..=name.len()).any(|at| fits(&name[at..], rest))
                }
            }
            !parts.is_empty() && fits(&name.chars().collect::<Vec<_>>(), parts)
        }
        Part::InPath(word) => {
            let top = folded(&root().to_string_lossy());
            let mut path: Vec<String> = top
                .split(std::path::is_separator)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect();
            path.extend(plain.names.iter().map(|name| folded(name)));
            // Written with a `/` before each name, and one with a mark of its own where a name ends.
            if word.contains('/') {
                path.iter().enumerate().any(|(at, _)| {
                    let path = format!("/{}", path[..=at].join("/"));
                    // The word begins in the name before its first `/`, and its last part begins the last.
                    let last = path.rfind('/').unwrap();
                    let in_last = word.len() - word.rfind('/').unwrap();
                    path.get(..last + in_last)
                        .is_some_and(|path| path.ends_with(word.as_str()))
                })
            } else {
                path.iter().any(|name| name.contains(word.as_str()))
            }
        }
    }
}

fn plain_filter(ask: &Ask, plain: &Plain) -> bool {
    let item = &plain.item;
    let name = folded(plain.names.last().unwrap());
    let in_days = |time: Option<std::time::SystemTime>, range: (Option<_>, Option<_>)| {
        range == (None, None)
            || time.is_some_and(|time| {
                range.0.is_none_or(|from| time >= from) && range.1.is_none_or(|until| time < until)
            })
    };
    let has_extension = |extension: &String| {
        item.kind == ItemKind::File
            && name
                .rsplit_once('.')
                .is_some_and(|(before, last)| !before.is_empty() && last == extension)
    };
    ask.all
        .iter()
        .all(|any| any.parts.iter().any(|part| plain_part(part, plain)) != any.not)
        && !ask.not_kinds.contains(&item.kind)
        && ask
            .extensions
            .iter()
            .all(|group| group.iter().any(has_extension))
        && (ask.size == (None, None)
            || item.kind == ItemKind::File
                && ask.size.0.is_none_or(|least| item.size >= least)
                && ask.size.1.is_none_or(|most| item.size <= most))
        && in_days(item.modified, ask.modified)
        && in_days(item.created, ask.created)
        && (ask.hidden || !plain.veiled)
}

/// Names and words of few letters, so that they meet.
const LETTERS: &str = "[aAb가각 .보1]{1,5}";

fn plain_items() -> impl Strategy<Value = Vec<Plain>> {
    let time = || prop::option::of((0..6_u64).prop_map(day));
    let size = prop_oneof![0..4_u64, Just(5 << 30)];
    let one = (
        prop::collection::vec(0..40_usize, 0..3),
        LETTERS,
        any::<bool>(),
        (0..8_u8, size, time(), time()),
    );
    prop::collection::vec(one, 1..40).prop_map(|all| {
        let mut items: Vec<Plain> = Vec::new();
        for (way, name, split, (kind, size, modified, created)) in all {
            let folders: Vec<&Plain> = items
                .iter()
                .filter(|plain| plain.item.kind == ItemKind::Folder)
                .collect();
            let above = way
                .first()
                .and_then(|at| folders.get(at % folders.len().max(1)));
            let (mut names, veiled) = above.map_or((Vec::new(), false), |plain| {
                (plain.names.clone(), plain.veiled)
            });
            // Names of dots alone lead somewhere else, and one that ends in a dot or a space is none there.
            let name = format!("{}n", if split { decomposed(&name) } else { name });
            names.push(name.clone());
            if items.iter().any(|plain| plain.names == names) {
                continue;
            }
            let hidden = kind == 7;
            let item = Item {
                size: if kind < 4 { size } else { 0 },
                modified,
                created,
                hidden,
                kind: match kind {
                    0..4 => ItemKind::File,
                    4 => ItemKind::Link,
                    _ => ItemKind::Folder,
                },
                ..file(&name)
            };
            items.push(Plain {
                names,
                item,
                veiled: veiled || hidden,
            });
        }
        items
    })
}

fn asks() -> impl Strategy<Value = Ask> {
    let word = || "[aAb가각 .보1n]{1,3}".prop_map(|word| folded(&word));
    let part = prop_oneof![
        4 => word().prop_map(Part::Has),
        1 => prop::collection::vec("[a가b?n]{0,2}".prop_map(|word| folded(&word)), 1..4).prop_map(Part::Like),
        1 => word().prop_map(Part::InPath),
        1 => (word(), word()).prop_map(|(a, b)| Part::InPath(format!("{a}/{b}"))),
        1 => Just(Part::InPath("top/a".into())),
    ];
    let group = (prop::collection::vec(part, 1..3), prop::bool::weighted(0.2))
        .prop_map(|(parts, not)| AnyOf { parts, not });
    let days = || {
        prop_oneof![
            4 => Just((None, None)),
            1 => (prop::option::of((0..6_u64).prop_map(day)), prop::option::of((0..6_u64).prop_map(day))),
        ]
    };
    let size = prop_oneof![
        4 => Just((None, None)),
        1 => (prop::option::of(0..4_u64), prop::option::of(0..4_u64)),
    ];
    let kinds = prop::collection::vec(
        prop_oneof![
            Just(ItemKind::File),
            Just(ItemKind::Folder),
            Just(ItemKind::Link)
        ],
        0..2,
    );
    let extensions = prop_oneof![
        5 => Just(vec![]),
        1 => Just(vec![vec!["an".to_owned(), "1n".to_owned(), "n".to_owned()]]),
    ];
    (
        prop::collection::vec(group, 0..4),
        kinds,
        extensions,
        size,
        (days(), days()),
        any::<bool>(),
    )
        .prop_map(
            |(all, not_kinds, extensions, size, (modified, created), hidden)| Ask {
                all,
                not_kinds,
                extensions,
                size,
                modified,
                created,
                hidden,
                also: None,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_search_gives_what_a_plain_filter_gives(items in plain_items(), asks in prop::collection::vec(asks(), 4)) {
        let mut store = Store::new(root());
        for plain in &items {
            let above = plain.names[..plain.names.len() - 1]
                .iter()
                .fold(root(), |path, name| path.join(name));
            let folder = store.find(&above).unwrap();
            store.put(folder, plain.item.clone()).unwrap();
        }
        let index = index(store);
        for ask in asks {
            let mut expected: Vec<String> = items
                .iter()
                .filter(|plain| plain_filter(&ask, plain))
                .map(|plain| plain.names.join("/"))
                .collect();
            expected.sort();
            for order in [Order::Best, Order::Path] {
                let mut found = found_in(&index, &ask, order);
                found.sort();
                prop_assert_eq!(&found, &expected, "{:?}", ask);
            }
        }
    }
}
