//! The menus of a pane's column heads, of a tab and of the 선택 button, drawn by the app
//! (THEME-07, [`crate::state::pane_menus`]): their items, their order, what each does, when each
//! can be chosen, and their keys, as the menus Slint drew had them.

use crate::i18n::{Lang, Localizer};
use crate::settings::AutoSizes;
use crate::state::menu::{MAX_DEPTH, MenuItem, depth_of};
use crate::state::pane_menus::{
    HeadMenuFacts, PANE_MENU_NAMES, SumFacts, SumList, TabMenuFacts, filter_menu, head_menu,
    pane_menus_words, select_menu, tab_menu,
};
use crate::state::view_menu::{ViewMenuFacts, view_menu};
use crate::state::{WornLine, WornMenu};

/// Each command's own name in angle brackets, for its key.
fn key(name: &str) -> String {
    format!("<{name}>")
}

fn ko(key: &str) -> String {
    Localizer::new(Lang::Ko).text(key, &[])
}

fn titles(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .map(|item| {
            if item.is_separator() {
                "-"
            } else {
                item.title.as_str()
            }
        })
        .collect()
}

fn ids(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.id.as_str())
        .collect()
}

fn enabled(items: &[MenuItem]) -> Vec<bool> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.enabled)
        .collect()
}

fn shortcuts(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.shortcut.as_str())
        .collect()
}

fn checks(items: &[MenuItem]) -> Vec<Option<bool>> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.checked)
        .collect()
}

/// A folder's pane showing the size and the date modified, those two columns in that order (and the
/// artist, for its mark).
fn folder_heads() -> HeadMenuFacts {
    let mut shows = vec![false; 19];
    shows[1] = true;
    shows[2] = true;
    shows[14] = true;
    HeadMenuFacts {
        place: 0,
        shows,
        columns: vec!["크기".into(), "수정한 날짜".into()],
        sums: None,
    }
}

/// 폴더 크기 ▸ of `items`, its last one.
fn sums_of(items: &[MenuItem]) -> &[MenuItem] {
    let last = items.last().expect("an item");
    assert_eq!(last.title, "폴더 크기");
    last.children().expect("a sub-menu")
}

/// How large the folders are (META-06): what is counted by itself has one mark, and only what can be done
/// can be chosen.
#[test]
fn the_heads_menu_counts_the_folders() {
    let menu = |place, sums| {
        let facts = HeadMenuFacts {
            place,
            sums: Some(sums),
            ..folder_heads()
        };
        head_menu(&facts, &ko, &key)
    };
    let items = menu(0, SumFacts::default());
    let sums = sums_of(&items);
    assert_eq!(
        titles(sums),
        [
            "자동 계산: 로컬 드라이브만",
            "자동 계산: 어디서나",
            "자동 계산: 하지 않음",
            "-",
            "선택한 폴더 계산",
            "이 목록 다시 계산",
            "계산 멈추기",
            "-",
            "크기 막대 보이기",
        ]
    );
    assert_eq!(
        ids(sums),
        [
            "local",
            "everywhere",
            "off",
            "chosen",
            "again",
            "stop",
            "bars"
        ]
        .map(|name| format!("sums:{name}"))
    );
    assert_eq!(checks(sums)[..3], [true, false, false].map(Some));
    assert_eq!(enabled(sums)[3..], [false, false, false, true]);

    let sums = SumFacts {
        auto: AutoSizes::Off,
        bars: true,
        chosen: true,
        list: SumList::Counting,
    };
    let items = menu(3, sums);
    let sums = sums_of(&items);
    assert_eq!(checks(sums)[..3], [false, false, true].map(Some));
    assert_eq!(checks(sums)[6], Some(true));
    assert!(enabled(sums).iter().all(|on| *on));
    assert!(depth_of(&items) < MAX_DEPTH);

    // Neither the trash nor 내 PC has folders to count.
    for place in [1, 2] {
        let items = menu(place, SumFacts::default());
        assert!(items.iter().all(|item| item.title != "폴더 크기"));
    }
}

/// An order by size has the folders counted in every view: the 보기 menu can stop that in each.
#[test]
fn the_view_menu_stops_the_count_in_every_view() {
    let columns = |mode, list| {
        let facts = ViewMenuFacts {
            mode,
            sums: Some(SumFacts {
                list,
                ..SumFacts::default()
            }),
            ..ViewMenuFacts::default()
        };
        let items = view_menu(&facts, &ko, &|_| String::new());
        let mut items = items.into_iter();
        items.find(|item| item.title == "열").expect("the columns")
    };
    assert!(columns(0, SumList::Idle).enabled);
    assert!(!columns(4, SumList::Idle).enabled);
    let counting = columns(4, SumList::Counting);
    assert!(counting.enabled);
    let items = counting.children().expect("a sub-menu");
    assert_eq!(ids(sums_of(items))[5], "sums:stop;done");
}

#[test]
fn a_folder_s_heads_menu_offers_its_columns_their_order_and_the_fit() {
    let items = head_menu(&folder_heads(), &ko, &key);
    assert_eq!(
        titles(&items),
        [
            "크기",
            "수정한 날짜",
            "만든 날짜",
            "접근한 날짜",
            "종류",
            "확장자",
            "속성",
            "경로",
            "라벨",
            "태그",
            "파일 정보",
            "-",
            "열 순서",
            "모든 열 너비 맞추기",
        ]
    );
    assert_eq!(
        ids(&items),
        [
            "column:1",
            "column:2",
            "column:4",
            "column:7",
            "column:3",
            "column:5",
            "column:6",
            "column:8",
            "column:17",
            "column:18",
            "",
            "",
            "command:fit-columns",
        ]
    );
    // Each column is checked while it shows, and nothing else has a mark.
    assert_eq!(
        checks(&items),
        [
            Some(true),
            Some(true),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            Some(false),
            None,
            None,
            None,
        ]
    );
    assert_eq!(shortcuts(&items)[12], "<fit-columns>");
    assert!(enabled(&items).iter().all(|on| *on));
    // 파일 정보 ▸ has the columns that are read from the files.
    let of_files = items[10].children().expect("a sub-menu");
    assert_eq!(
        titles(of_files),
        [
            "이미지 크기",
            "촬영한 날짜",
            "재생 시간",
            "가수",
            "앨범",
            "PDF 쪽수"
        ]
    );
    assert_eq!(
        ids(of_files),
        [11, 12, 13, 14, 15, 16].map(|n| format!("column:{n}"))
    );
    assert_eq!(
        checks(of_files),
        [false, false, false, true, false, false].map(Some)
    );
    // 열 순서 ▸ a column ▸ its moves: the first goes only right, the last only left.
    let order = items[12].children().expect("a sub-menu");
    assert_eq!(titles(order), ["크기", "수정한 날짜"]);
    let first = order[0].children().expect("a sub-menu");
    let last = order[1].children().expect("a sub-menu");
    assert_eq!(titles(first), ["왼쪽으로", "오른쪽으로"]);
    assert_eq!(ids(first), ["move-column:0:0", "move-column:0:2"]);
    assert_eq!(enabled(first), [false, true]);
    assert_eq!(ids(last), ["move-column:1:0", "move-column:1:3"]);
    assert_eq!(enabled(last), [true, false]);
}

#[test]
fn the_trash_and_this_pc_offer_their_own_columns() {
    let trash = head_menu(
        &HeadMenuFacts {
            place: 1,
            ..folder_heads()
        },
        &ko,
        &key,
    );
    assert_eq!(
        titles(&trash)[..5],
        ["원래 위치", "삭제한 날짜", "크기", "종류", "확장자"]
    );
    assert_eq!(
        ids(&trash)[..5],
        ["column:9", "column:10", "column:1", "column:3", "column:5"]
    );
    let pc = head_menu(
        &HeadMenuFacts {
            place: 2,
            ..folder_heads()
        },
        &ko,
        &key,
    );
    assert_eq!(
        titles(&pc),
        [
            "크기",
            "종류",
            "확장자",
            "-",
            "열 순서",
            "모든 열 너비 맞추기"
        ]
    );
}

/// A collection and the list of a label or a tag have files of folders: they have a folder's columns, and folders
/// whose sizes are counted.
#[test]
fn what_lists_files_of_many_places_offers_the_columns_of_a_folder() {
    let heads = |place| {
        let facts = HeadMenuFacts {
            place,
            sums: Some(SumFacts::default()),
            ..folder_heads()
        };
        head_menu(&facts, &ko, &key)
    };
    for place in 3..=5 {
        assert_eq!(heads(place), heads(0), "place {place}");
    }
}

#[test]
fn the_heads_menu_turns_off_what_one_column_or_none_cannot_do() {
    let one = head_menu(
        &HeadMenuFacts {
            columns: vec!["크기".into()],
            ..folder_heads()
        },
        &ko,
        &key,
    );
    let at = one.len();
    assert!(!one[at - 2].enabled, "열 순서 with one column");
    assert!(one[at - 1].enabled, "the fit with one column");
    let none = head_menu(
        &HeadMenuFacts {
            columns: Vec::new(),
            ..folder_heads()
        },
        &ko,
        &key,
    );
    let at = none.len();
    assert!(!none[at - 2].enabled, "열 순서 with no column");
    assert!(!none[at - 1].enabled, "the fit with no column");
    // Shows that a pane does not tell (a shorter list) are hidden columns.
    let short = head_menu(
        &HeadMenuFacts {
            shows: vec![false, true],
            ..folder_heads()
        },
        &ko,
        &key,
    );
    assert_eq!(checks(&short)[..2], [Some(true), Some(false)]);
}

/// The 보기 menu's 열 ▸ has the heads' menu's items, each giving the keys back to the panes
/// (`;done`).
#[test]
fn the_view_menu_s_columns_are_the_heads_menu() {
    for place in 0..=5 {
        has_the_columns_of_the_heads(&HeadMenuFacts {
            place,
            ..folder_heads()
        });
    }
}

fn has_the_columns_of_the_heads(heads: &HeadMenuFacts) {
    let facts = ViewMenuFacts {
        place: heads.place,
        shows: heads.shows.clone(),
        columns: heads.columns.clone(),
        ..ViewMenuFacts::default()
    };
    let view = view_menu(&facts, &ko, &key);
    let columns = view
        .iter()
        .find(|item| item.title == "열")
        .and_then(MenuItem::children)
        .expect("열 ▸");
    let head = head_menu(heads, &ko, &key);
    assert_eq!(titles(columns), titles(&head));
    assert_eq!(checks(columns), checks(&head));
    assert_eq!(enabled(columns), enabled(&head));
    assert_eq!(shortcuts(columns), shortcuts(&head));
    let done: Vec<String> = ids(&head)
        .iter()
        .map(|id| {
            if id.is_empty() {
                String::new()
            } else {
                format!("{id};done")
            }
        })
        .collect();
    assert_eq!(ids(columns), done);
}

#[test]
fn a_tab_s_menu_has_its_items_in_their_order_with_their_keys() {
    let facts = TabMenuFacts {
        closable: true,
        can_close_others: true,
        can_close_right: true,
        pinned: false,
        can_reopen: true,
    };
    let items = tab_menu(facts, &ko, &key);
    assert_eq!(
        titles(&items),
        [
            "닫기",
            "다른 탭 닫기",
            "오른쪽 탭 닫기",
            "-",
            "복제",
            "고정",
            "반대 패널로 옮기기",
            "-",
            "닫은 탭 다시 열기",
        ]
    );
    assert_eq!(
        ids(&items),
        [
            "close",
            "close-others",
            "close-right",
            "duplicate",
            "pin",
            "move-other",
            "reopen",
        ]
    );
    assert_eq!(
        shortcuts(&items),
        ["<close-tab>", "", "", "", "", "", "<reopen-tab>"]
    );
    assert!(enabled(&items).iter().all(|on| *on));
    assert!(checks(&items).iter().all(Option::is_none));
}

#[test]
fn a_tab_s_menu_turns_off_what_the_tab_cannot_do_and_says_unpin_for_a_pinned_one() {
    let alone = tab_menu(
        TabMenuFacts {
            pinned: true,
            ..TabMenuFacts::default()
        },
        &ko,
        &key,
    );
    assert_eq!(titles(&alone)[5], "고정 풀기");
    // Only 복제 and 고정 풀기 are left to a pane's one tab with nothing to reopen.
    assert_eq!(
        enabled(&alone),
        [false, false, false, true, true, false, false]
    );
    let each = |facts: TabMenuFacts| enabled(&tab_menu(facts, &ko, &key));
    assert_eq!(
        each(TabMenuFacts {
            closable: true,
            ..TabMenuFacts::default()
        }),
        [true, false, false, true, true, true, false]
    );
    assert!(
        each(TabMenuFacts {
            can_close_others: true,
            ..TabMenuFacts::default()
        })[1]
    );
    assert!(
        each(TabMenuFacts {
            can_close_right: true,
            ..TabMenuFacts::default()
        })[2]
    );
    assert!(
        each(TabMenuFacts {
            can_reopen: true,
            ..TabMenuFacts::default()
        })[6]
    );
}

#[test]
fn the_select_menu_has_its_items_in_their_order_with_their_keys() {
    for checkboxes in [false, true] {
        let items = select_menu(checkboxes, &ko, &key);
        assert_eq!(
            titles(&items),
            [
                "모두 선택",
                "선택 해제",
                "선택 반전",
                "-",
                "패턴으로 선택…",
                "같은 확장자 선택",
                "-",
                "체크박스로 선택",
            ]
        );
        assert_eq!(
            ids(&items),
            [
                "select-all",
                "clear-selection",
                "invert-selection",
                "select-pattern",
                "select-same-extension",
                "toggle-checkboxes",
            ]
        );
        assert_eq!(
            shortcuts(&items),
            [
                "<select-all>",
                "<clear-selection>",
                "<invert-selection>",
                "<select-pattern>",
                "<select-same-extension>",
                "",
            ]
        );
        assert_eq!(
            checks(&items),
            [None, None, None, None, None, Some(checkboxes)]
        );
        assert!(enabled(&items).iter().all(|on| *on));
    }
}

/// The menus take the words of the window's language (I18N-01): in English, the heads' menu, a
/// tab's and the 선택 menu read as the English window says them, the column titles as the heads
/// show them.
#[test]
fn the_pane_menus_speak_the_english_window_s_words() {
    let en = |key: &str| Localizer::new(Lang::En).text(key, &[]);
    let heads = head_menu(
        &HeadMenuFacts {
            columns: vec!["Size".into(), "Date Modified".into()],
            ..folder_heads()
        },
        &en,
        &key,
    );
    // "Type", and "Kind" on macOS, as Finder says.
    let kind = en("column-kind");
    assert_eq!(
        titles(&heads),
        [
            "Size",
            "Date Modified",
            "Date Created",
            "Date Accessed",
            kind.as_str(),
            "Extension",
            "Attributes",
            "Path",
            "Label",
            "Tags",
            "File Details",
            "-",
            "Column Order",
            "Size All Columns to Fit",
        ]
    );
    let order = heads[12].children().expect("a sub-menu");
    assert_eq!(titles(order), ["Size", "Date Modified"]);
    assert_eq!(
        titles(order[0].children().expect("a sub-menu")),
        ["Move Left", "Move Right"]
    );
    let facts = TabMenuFacts {
        pinned: true,
        ..TabMenuFacts::default()
    };
    assert_eq!(
        titles(&tab_menu(facts, &en, &key)),
        [
            "Close",
            "Close Other Tabs",
            "Close Tabs to the Right",
            "-",
            "Duplicate",
            "Unpin",
            "Move to Other Pane",
            "-",
            "Reopen Closed Tab",
        ]
    );
    assert_eq!(
        titles(&select_menu(true, &en, &key)),
        [
            "Select All",
            "Select None",
            "Invert Selection",
            "-",
            "Select by Pattern…",
            "Select Same Extension",
            "-",
            "Select with Check Boxes",
        ]
    );
}

#[test]
fn the_filter_s_menu_marks_the_way_chosen() {
    for chosen in 0..3 {
        let items = filter_menu(chosen, &WornMenu::default(), &ko, &key);
        assert_eq!(
            titles(&items),
            [
                "와일드카드 (*, ?)",
                "글자 그대로",
                "정규식",
                "-",
                "라벨·태그로 거르기",
                "-",
                "하위 폴더에서 찾기…"
            ]
        );
        assert_eq!(
            ids(&items),
            [
                "filter-wildcards",
                "filter-text",
                "filter-regex",
                "",
                "search"
            ]
        );
        let marks: Vec<Option<bool>> = items.iter().map(|item| item.checked).collect();
        assert_eq!(marks[..3], [0, 1, 2].map(|n| Some(n == chosen)));
        assert!(!items[4].enabled, "nothing of the list has one");
    }
}

#[test]
fn the_filter_s_menu_offers_the_labels_and_tags_of_the_list() {
    let line = |id: &str, title: &str, chosen| WornLine {
        id: id.to_owned(),
        title: title.to_owned(),
        chosen,
    };
    let worn = WornMenu {
        any: false,
        lines: vec![
            line("filter-worn:label:red", "중요 (2)", true),
            line("filter-worn:tag:여행", "여행 (1)", false),
        ],
    };
    let items = filter_menu(0, &worn, &ko, &key);
    assert!(items[4].enabled);
    let wears = items[4].children().expect("a sub-menu");
    assert_eq!(
        titles(wears),
        ["라벨이나 태그가 있는 것 모두", "-", "중요 (2)", "여행 (1)"]
    );
    assert_eq!(
        ids(wears),
        [
            "filter-worn-any",
            "filter-worn:label:red",
            "filter-worn:tag:여행"
        ]
    );
    assert_eq!(
        checks(wears),
        [Some(false), Some(true), Some(false)],
        "what is chosen has a mark"
    );
    assert!(depth_of(&items) < MAX_DEPTH);
    // Chosen, and nothing has one any more: it can be taken off.
    let any = WornMenu {
        any: true,
        lines: Vec::new(),
    };
    let items = filter_menu(0, &any, &ko, &key);
    assert!(items[4].enabled);
    let wears = items[4].children().expect("a sub-menu");
    assert_eq!(checks(wears), [Some(true)]);
}

#[test]
fn the_pane_menus_fit_in_the_levels_the_window_draws() {
    let heads = head_menu(&folder_heads(), &ko, &key);
    assert_eq!(depth_of(&heads), 2, "열 순서 ▸ a column ▸");
    assert!(depth_of(&heads) < MAX_DEPTH);
    assert_eq!(depth_of(&tab_menu(TabMenuFacts::default(), &ko, &key)), 0);
    assert_eq!(depth_of(&select_menu(false, &ko, &key)), 0);
}

/// Every word the menus here ask for is one the window has.
#[test]
fn the_pane_menus_take_the_window_s_words() {
    let words = pane_menus_words();
    let window: Vec<&str> = crate::ui_bridge::tr_keys().collect();
    for word in &words {
        assert!(window.contains(&word.as_str()), "{word}");
    }
    for key in [
        "column-original",
        "column-path",
        "view-column-left",
        "view-fit-columns",
        "sizes-menu",
        "sizes-stop",
        "common-close",
        "tab-pin",
        "tab-unpin",
        "tab-reopen",
        "select-none",
        "select-checkboxes",
    ]
    .into_iter()
    .chain(PANE_MENU_NAMES)
    {
        assert!(words.iter().any(|word| word == key), "{key}");
    }
}
