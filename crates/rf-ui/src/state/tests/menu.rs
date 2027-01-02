//! The menu the app draws (THEME-07, [`crate::state::menu`]): what its keys, the pointer and the
//! wheel do, how tall its panels are, and the 보기 menu's items ([`crate::state::view_menu`]).

use rf_archive::NameEncoding;

use crate::i18n::{Lang, Localizer};
use crate::settings::{ArchiveSettings, Density, FontScale, ThemeChoice};
use crate::state::Column;
use crate::state::menu::{
    MAX_DEPTH, MenuId, MenuItem, MenuKey, MenuMetrics, MenuModel, MenuOutcome, depth_of,
    menu_height, starts_with,
};
use crate::state::view_menu::{
    PATH_FORMS, ResidentFacts, UpdateFacts, ViewMenuFacts, ViewerFacts, WinxFacts, view_menu,
    view_menu_words,
};
use crate::theme;

/// The heights of the built-in light theme at 보통 and 100 %, in a window `room` tall.
fn normal(room: f32) -> MenuMetrics {
    let tokens = theme::builtin(ThemeChoice::Light, false, false);
    MenuMetrics::from_tokens(tokens.size.row_height, tokens.size.gap_xs, room)
}

fn item(title: &str) -> MenuItem {
    MenuItem::item(format!("id:{title}"), title)
}

fn id(title: &str) -> MenuOutcome {
    MenuOutcome::Activated(MenuId::new(format!("id:{title}")))
}

fn open(items: Vec<MenuItem>) -> MenuModel {
    MenuModel::new(items, normal(800.0))
}

/// A, —, B (off), C, —, D.
fn with_gaps() -> MenuModel {
    open(vec![
        item("A"),
        MenuItem::separator(),
        item("B").enabled_if(false),
        item("C"),
        MenuItem::separator(),
        item("D"),
    ])
}

#[test]
fn a_menu_opens_with_nothing_keyed_and_the_keys_pass_separators_and_disabled_items() {
    let mut menu = with_gaps();
    assert_eq!(menu.current(0), None);
    // Enter with nothing keyed chooses nothing.
    assert_eq!(menu.key(MenuKey::Enter), MenuOutcome::Ignored);
    for want in [0, 3, 5, 0] {
        assert_eq!(menu.key(MenuKey::Down), MenuOutcome::Moved);
        assert_eq!(menu.current(0), Some(want));
    }
    for want in [5, 3, 0, 5] {
        assert_eq!(menu.key(MenuKey::Up), MenuOutcome::Moved);
        assert_eq!(menu.current(0), Some(want));
    }
    // ↑ first goes to the last item.
    let mut menu = with_gaps();
    menu.key(MenuKey::Up);
    assert_eq!(menu.current(0), Some(5));
    // A menu where nothing can be chosen keys nothing.
    let mut menu = open(vec![item("A").enabled_if(false), MenuItem::separator()]);
    assert_eq!(menu.key(MenuKey::Down), MenuOutcome::Ignored);
    assert_eq!(menu.key(MenuKey::End), MenuOutcome::Ignored);
    assert_eq!(menu.current(0), None);
}

#[test]
fn home_and_end_go_to_the_first_and_the_last_item() {
    let mut menu = open(vec![
        item("off").enabled_if(false),
        item("A"),
        item("B"),
        item("C"),
        MenuItem::separator(),
    ]);
    assert_eq!(menu.key(MenuKey::End), MenuOutcome::Moved);
    assert_eq!(menu.current(0), Some(3));
    assert_eq!(menu.key(MenuKey::Home), MenuOutcome::Moved);
    assert_eq!(menu.current(0), Some(1));
    menu.key(MenuKey::Down);
    assert_eq!(menu.key(MenuKey::Enter), id("B"));
}

/// 보기 ▸ 정렬 ▸ 2차 정렬, as letters.
fn nested() -> MenuModel {
    open(vec![
        item("Hidden"),
        MenuItem::submenu(
            "Sort",
            vec![
                item("Name"),
                MenuItem::submenu("Then", vec![item("None"), item("Size")]),
                item("Folders first"),
            ],
        ),
        MenuItem::submenu("Off", vec![item("X")]).enabled_if(false),
    ])
}

#[test]
fn right_opens_a_sub_menu_and_left_and_esc_close_one_level_only() {
    let mut menu = nested();
    menu.key(MenuKey::Down);
    // → on an item without a sub-menu does nothing.
    assert_eq!(menu.key(MenuKey::Right), MenuOutcome::Ignored);
    menu.key(MenuKey::Down);
    assert_eq!(menu.keyed().map(|item| item.title.as_str()), Some("Sort"));
    assert_eq!(menu.key(MenuKey::Right), MenuOutcome::Opened(1));
    assert_eq!(menu.depth(), 1);
    // A sub-menu opens with nothing keyed; the keys go on in it.
    assert_eq!(menu.current(1), None);
    menu.key(MenuKey::Down);
    menu.key(MenuKey::Down);
    // Enter opens a sub-menu too.
    assert_eq!(menu.key(MenuKey::Enter), MenuOutcome::Opened(2));
    assert_eq!(menu.items_at(2).len(), 2);
    menu.key(MenuKey::End);
    assert_eq!(menu.current(2), Some(1));
    // Esc closes the deepest level alone, and its item stays keyed above.
    assert_eq!(menu.key(MenuKey::Esc), MenuOutcome::Closed(2));
    assert_eq!((menu.depth(), menu.current(1)), (1, Some(1)));
    // So does ←.
    assert_eq!(menu.key(MenuKey::Left), MenuOutcome::Closed(1));
    assert_eq!((menu.depth(), menu.current(0)), (0, Some(1)));
    // ← in the menu itself does nothing; Esc there closes it.
    assert_eq!(menu.key(MenuKey::Left), MenuOutcome::Ignored);
    assert_eq!(menu.depth(), 0);
    assert_eq!(menu.key(MenuKey::Esc), MenuOutcome::Dismissed);
    // The sub-menu that cannot be chosen now is passed by, and opens neither way.
    let mut menu = nested();
    menu.key(MenuKey::End);
    assert_eq!(menu.current(0), Some(1));
    assert_eq!(menu.click(0, 2), MenuOutcome::Ignored);
    assert_eq!(menu.depth(), 0);
    // A choice deep down says its item.
    let mut menu = nested();
    for key in [
        MenuKey::End,
        MenuKey::Right,
        MenuKey::End,
        MenuKey::Up,
        MenuKey::Right,
        MenuKey::End,
    ] {
        menu.key(key);
    }
    assert_eq!(menu.key(MenuKey::Enter), id("Size"));
}

#[test]
fn a_letter_goes_to_the_next_item_starting_with_it_around_the_end() {
    let mut menu = open(vec![
        item("Sort"),
        item("show hidden"),
        item("Tabs"),
        item("Size"),
        item("Settings").enabled_if(false),
    ]);
    for (typed, want) in [('s', 0), ('s', 1), ('S', 3), ('s', 0), ('t', 2), ('T', 2)] {
        assert_eq!(
            menu.key(MenuKey::Char(typed)),
            MenuOutcome::Moved,
            "{typed}"
        );
        assert_eq!(menu.current(0), Some(want), "{typed}");
    }
    assert_eq!(menu.key(MenuKey::Char('x')), MenuOutcome::Ignored);
    assert_eq!(menu.current(0), Some(2));

    // Hangul: the syllable itself, or its leading consonant as a keyboard types it.
    let mut menu = open(vec![
        item("정렬"),
        item("보기 방식"),
        item("작업 패널"),
        item("열"),
        item("짝"),
    ]);
    for (typed, want) in [
        ('ㅈ', 0),
        ('ㅈ', 2),
        ('ㅈ', 0),
        ('정', 0),
        ('ㅂ', 1),
        ('열', 3),
    ] {
        assert_eq!(
            menu.key(MenuKey::Char(typed)),
            MenuOutcome::Moved,
            "{typed}"
        );
        assert_eq!(menu.current(0), Some(want), "{typed}");
    }
    // ㅇ starts 열; ㅉ is a consonant of its own; a syllable is only itself.
    menu.key(MenuKey::Home);
    menu.key(MenuKey::Char('ㅇ'));
    assert_eq!(menu.current(0), Some(3));
    menu.key(MenuKey::Char('ㅉ'));
    assert_eq!(menu.current(0), Some(4));
    assert_eq!(menu.key(MenuKey::Char('저')), MenuOutcome::Ignored);
    // As far as the first character goes, and the conjoining jamo too.
    assert!(starts_with("정렬", '\u{110C}'));
    assert!(!starts_with("정렬", 'ㄹ'));
    assert!(starts_with("Éclair", 'é'));
    assert!(!starts_with("", 'a'));
}

#[test]
fn the_pointer_keys_an_item_and_resting_opens_its_sub_menu() {
    let mut menu = nested();
    // A separator or an item that cannot be chosen keys nothing.
    assert_eq!(menu.hover(0, 2), MenuOutcome::Ignored);
    assert_eq!(menu.current(0), None);
    assert_eq!(menu.hover(0, 1), MenuOutcome::Moved);
    // The same row again changes nothing.
    assert_eq!(menu.hover(0, 1), MenuOutcome::Ignored);
    assert_eq!(menu.depth(), 0);
    assert_eq!(menu.settle(), MenuOutcome::Opened(1));
    assert_eq!(menu.current(1), None);
    // Into the sub-menu, and back over another item of the menu: the sub-menu stays until
    // the pointer rests there.
    menu.hover(1, 1);
    assert_eq!(menu.settle(), MenuOutcome::Opened(2));
    menu.hover(0, 0);
    assert_eq!(menu.depth(), 2);
    assert_eq!(menu.settle(), MenuOutcome::Closed(1));
    assert_eq!(menu.depth(), 0);
    // A click on a sub-menu opens it at once; on an item it chooses it; on what cannot be
    // chosen it does nothing.
    assert_eq!(menu.click(0, 1), MenuOutcome::Opened(1));
    assert_eq!(menu.click(0, 1), MenuOutcome::Ignored);
    assert_eq!(menu.depth(), 1);
    assert_eq!(menu.click(1, 2), id("Folders first"));
    assert_eq!(menu.click(0, 2), MenuOutcome::Ignored);
    assert_eq!(menu.click(5, 0), MenuOutcome::Ignored);
    assert_eq!(menu.hover(5, 0), MenuOutcome::Ignored);
}

#[test]
fn menu_height_is_its_rows_or_the_most_that_fits() {
    let items = vec![item("A"), MenuItem::separator(), item("B")];
    assert_eq!(menu_height(&items, 32.0, 9.0, 100.0), (73.0, false));
    assert_eq!(menu_height(&items, 32.0, 9.0, 73.0), (73.0, false));
    assert_eq!(menu_height(&items, 32.0, 9.0, 60.0), (60.0, true));
    assert_eq!(menu_height(&[], 32.0, 9.0, 60.0), (0.0, false));
}

/// The heights are the theme's: the lists' row, a separator of two `gap-xs` and a line, a
/// padding of `gap-xs`, at every density and size of text.
#[test]
fn the_heights_come_from_the_tokens() {
    for density in [Density::Compact, Density::Normal, Density::Roomy] {
        for scale in FontScale::ALL {
            let tokens = theme::scaled(
                theme::builtin(ThemeChoice::Light, false, false),
                density,
                scale,
            );
            let size = &tokens.size;
            let metrics = MenuMetrics::from_tokens(size.row_height, size.gap_xs, 560.0);
            assert_eq!(metrics.row, size.row_height);
            assert_eq!(metrics.separator, 2.0 * size.gap_xs + 1.0);
            assert_eq!(metrics.pad, size.gap_xs);
            // A row holds its text: the lists' rule.
            assert!(metrics.row >= theme::line(tokens.font.body) + theme::ROW_PADDING);
            // The panel may reach the window's edges: its own padding is the gap.
            assert_eq!(metrics.max_rows(), 560.0 - 2.0 * size.gap_xs);
        }
    }
}

#[test]
fn the_wheel_scrolls_a_panel_within_its_rows() {
    let items: Vec<MenuItem> = (0..30).map(|i| item(&format!("Item {i}"))).collect();
    let metrics = normal(320.0);
    let mut menu = MenuModel::new(items.clone(), metrics);
    let (height, scrolls) = menu.height(0);
    assert!(scrolls);
    assert_eq!(height, metrics.max_rows());
    let most = 30.0 * metrics.row - height;
    assert_eq!(menu.wheel(0, -10.0), MenuOutcome::Ignored);
    assert_eq!(menu.wheel(0, 50.0), MenuOutcome::Moved);
    assert_eq!(menu.scroll(0), 50.0);
    menu.wheel(0, 10_000.0);
    assert_eq!(menu.scroll(0), most);
    assert_eq!(menu.wheel(0, 1.0), MenuOutcome::Ignored);
    // A taller window scrolls less, and a level that is not open not at all.
    menu.set_metrics(normal(800.0));
    assert_eq!(menu.scroll(0), 30.0 * metrics.row - menu.height(0).0);
    assert_eq!(menu.wheel(3, 10.0), MenuOutcome::Ignored);
}

/// A window that changes its height while a menu shows keeps the keyed item in view: a smaller
/// one scrolls it into view. The same window again (each key and move lays the menu out anew)
/// leaves the wheel's scroll as it is.
#[test]
fn a_smaller_window_keeps_the_keyed_item_in_view() {
    let items: Vec<MenuItem> = (0..30).map(|i| item(&format!("Item {i}"))).collect();
    let mut menu = MenuModel::new(items, normal(1200.0));
    menu.key(MenuKey::End);
    assert!(!menu.height(0).1);
    menu.set_metrics(normal(320.0));
    assert!(menu.height(0).1);
    assert!(menu.keyed_in_view(0));
    assert!(menu.scroll(0) > 0.0);
    menu.wheel(0, -10_000.0);
    assert_eq!(menu.scroll(0), 0.0);
    assert!(!menu.keyed_in_view(0));
    menu.set_metrics(normal(320.0));
    assert_eq!(menu.scroll(0), 0.0);
}

/// The English 보기 menu at 넉넉하게 and 130 % in the smallest window, 900 × 560, of an installed
/// Windows build, whose 설정 has the most rows.
fn roomy_english_view_menu() -> MenuModel {
    let tokens = theme::scaled(
        theme::builtin(ThemeChoice::Light, false, false),
        Density::Roomy,
        FontScale::Largest,
    );
    let metrics = MenuMetrics::from_tokens(tokens.size.row_height, tokens.size.gap_xs, 560.0);
    let english = Localizer::new(Lang::En);
    let word = |key: &str| english.text(key, &[]);
    let key = |_: &str| String::new();
    let facts = ViewMenuFacts {
        columns: ["Size", "Date modified", "Type"].map(String::from).to_vec(),
        system_menu_offered: true,
        winx: Some(WinxFacts::default()),
        resident: Some(ResidentFacts::default()),
        update: Some(UpdateFacts::default()),
        removal_offer: 2,
        tabs: 3,
        active_tab: 1,
        ..ViewMenuFacts::default()
    };
    MenuModel::new(view_menu(&facts, &word, &key), metrics)
}

/// Goes down every item of the deepest level, and into each sub-menu: each item the keys reach
/// shows whole in its panel. Returns how many of the levels scrolled.
fn walk(menu: &mut MenuModel, path: &mut Vec<String>) -> usize {
    let level = menu.depth();
    let mut scrolled = usize::from(menu.height(level).1);
    let count = menu.items_at(level).len();
    let selectable = menu
        .items_at(level)
        .iter()
        .filter(|item| item.is_selectable())
        .count();
    menu.key(MenuKey::Home);
    for _ in 0..selectable {
        assert!(
            menu.keyed_in_view(level),
            "{path:?} {:?}",
            menu.current(level)
        );
        let at = menu.current(level).expect("an item is keyed");
        let item = &menu.items_at(level)[at];
        if item.children().is_some() {
            path.push(item.title.clone());
            assert_eq!(menu.key(MenuKey::Right), MenuOutcome::Opened(level + 1));
            scrolled += walk(menu, path);
            assert_eq!(menu.key(MenuKey::Left), MenuOutcome::Closed(level + 1));
            assert_eq!(menu.current(level), Some(at));
            path.pop();
        }
        menu.key(MenuKey::Down);
    }
    // End, and the last item shows; Home, and the first.
    menu.key(MenuKey::End);
    assert!(menu.keyed_in_view(level), "{path:?} the last of {count}");
    menu.key(MenuKey::Home);
    assert!(menu.keyed_in_view(level), "{path:?} the first");
    assert_eq!(menu.scroll(level), 0.0, "{path:?}");
    scrolled
}

#[test]
fn a_menu_taller_than_the_window_scrolls_to_every_item() {
    let mut menu = roomy_english_view_menu();
    let metrics = menu.metrics();
    // 설정 has more rows than fit: it scrolls, and shows the most that fits.
    let settings = menu
        .items()
        .iter()
        .position(|item| item.title == "Settings")
        .expect("the 보기 menu has 설정");
    let rows = menu.items()[settings]
        .children()
        .expect("a sub-menu")
        .to_vec();
    let (height, scrolls) = menu_height(&rows, metrics.row, metrics.separator, metrics.max_rows());
    assert!(scrolls, "설정 scrolls at 넉넉하게 and 130 %");
    assert_eq!(height, metrics.max_rows());
    // Its panel, padding and all, stays inside the window.
    assert!(height + 2.0 * metrics.pad <= 560.0);
    // The keys reach every item of every level, each in view.
    let scrolled = walk(&mut menu, &mut Vec::new());
    assert!(scrolled >= 1);
    // ↑ from the first goes round to the last of 설정, which scrolls into view.
    let mut menu = roomy_english_view_menu();
    menu.key(MenuKey::Home);
    while menu.current(0) != Some(settings) {
        menu.key(MenuKey::Down);
    }
    menu.key(MenuKey::Right);
    menu.key(MenuKey::Up);
    let last = rows.iter().rposition(MenuItem::is_selectable);
    assert_eq!(menu.current(1), last);
    assert!(menu.scroll(1) > 0.0);
    assert!(menu.keyed_in_view(1));
}

/// 설정 at 보통 and 100 % in the smallest window, 900 × 560: its rows and separators are the
/// tokens' (rows of `row-height`, separators of `2 × gap-xs + 1`), and its panel may reach the
/// window's edges, its own padding the only gap. No text is measured. It shows whole on macOS (the
/// app's own removal at its bottom) with 16 rows and 3 separators. An installed Windows build has one
/// row more than there is room for, and scrolls by it.
#[test]
fn settings_stays_inside_the_smallest_window_at_normal_density() {
    let metrics = normal(560.0);
    let ko = Localizer::new(Lang::Ko);
    let title = ko.text("view-settings", &[]);
    let mac = ViewMenuFacts {
        resident: Some(ResidentFacts::default()),
        viewer: Some(ViewerFacts::default()),
        removal_offer: 1,
        ..ViewMenuFacts::default()
    };
    let windows = ViewMenuFacts {
        system_menu_offered: true,
        winx: Some(WinxFacts::default()),
        resident: Some(ResidentFacts::default()),
        removal_offer: 2,
        ..ViewMenuFacts::default()
    };
    for (facts, rows_and_separators, px, scrolls) in [
        (&mac, (16, 3), 539.0, false),
        (&windows, (17, 3), metrics.max_rows(), true),
    ] {
        let items = korean(facts);
        let rows = sub(&items, &title);
        let separators = rows.iter().filter(|item| item.is_separator()).count();
        assert_eq!((rows.len() - separators, separators), rows_and_separators);
        let whole = menu_height(rows, metrics.row, metrics.separator, metrics.max_rows());
        assert_eq!(whole, (px, scrolls), "{metrics:?}");
        assert!(px + 2.0 * metrics.pad <= 560.0);
        // The keys reach its last item.
        let mut menu = MenuModel::new(items.clone(), metrics);
        while menu.keyed().map(|item| item.title.as_str()) != Some(&title) {
            menu.key(MenuKey::Down);
        }
        menu.key(MenuKey::Right);
        assert_eq!(menu.height(1), whole);
        menu.key(MenuKey::Up);
        let last = rows.iter().rposition(MenuItem::is_selectable);
        assert_eq!(menu.current(1), last);
        assert!(menu.keyed_in_view(1));
    }
}

#[test]
fn no_menu_goes_deeper_than_its_panels() {
    let menu = roomy_english_view_menu();
    // 보기 ▸ 열 ▸ 열 순서 ▸ a column: the deepest.
    assert_eq!(depth_of(menu.items()) + 1, MAX_DEPTH);
}

#[test]
fn new_words_keep_the_open_levels_and_the_keyed_items() {
    let ko = Localizer::new(Lang::Ko);
    let en = Localizer::new(Lang::En);
    let none = |_: &str| String::new();
    let facts = ViewMenuFacts::default();
    let items = |words: &Localizer| view_menu(&facts, &|key: &str| words.text(key, &[]), &none);
    let mut menu = MenuModel::new(items(&ko), normal(800.0));
    menu.key(MenuKey::Down);
    menu.key(MenuKey::Down);
    menu.key(MenuKey::Right);
    menu.key(MenuKey::Down);
    assert_eq!(menu.items()[1].title, "정렬");
    menu.set_items(items(&en));
    assert_eq!(menu.items()[1].title, "Sort By");
    assert_eq!(
        (menu.depth(), menu.current(0), menu.current(1)),
        (1, Some(1), Some(0))
    );
    assert_eq!(menu.items_at(1)[0].title, "Name");
    // A sub-menu that cannot be opened any more closes.
    let off = ViewMenuFacts {
        place: 2,
        ..ViewMenuFacts::default()
    };
    menu.set_items(view_menu(&off, &|key: &str| en.text(key, &[]), &none));
    assert_eq!(menu.depth(), 0);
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

fn korean(facts: &ViewMenuFacts) -> Vec<MenuItem> {
    let ko = Localizer::new(Lang::Ko);
    let keys = |name: &str| format!("<{name}>");
    view_menu(facts, &|key: &str| ko.text(key, &[]), &keys)
}

fn sub<'a>(items: &'a [MenuItem], title: &str) -> &'a [MenuItem] {
    items
        .iter()
        .find(|item| item.title == title)
        .and_then(MenuItem::children)
        .unwrap_or_else(|| panic!("a sub-menu {title}"))
}

fn checked(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .filter(|item| item.checked == Some(true))
        .map(|item| item.title.as_str())
        .collect()
}

/// 새 창, 창 닫기 and 끝내기 (LAY-07) end 배치, after a line: their commands and keys, and no
/// mark.
#[test]
fn the_view_menu_opens_and_closes_windows_and_ends_the_app() {
    let items = korean(&ViewMenuFacts::default());
    let layout = sub(&items, "배치");
    let at = layout.len() - 3;
    assert!(layout[at - 1].is_separator());
    let windows: Vec<(&str, &str, &str, Option<bool>)> = layout[at..]
        .iter()
        .map(|item| {
            (
                item.title.as_str(),
                item.id.as_str(),
                item.shortcut.as_str(),
                item.checked,
            )
        })
        .collect();
    assert_eq!(
        windows,
        [
            ("새 창", "command:new-window", "<new-window>", None),
            ("창 닫기", "command:close-window", "<close-window>", None),
            ("끝내기", "command:quit", "<quit>", None),
        ]
    );
}

/// 하위 파일 모아 보기 of 보기 방식 (FIND-06), and what the menu has only while the list is one of
/// what is below the folder.
#[test]
fn the_view_menu_shows_what_is_below_the_folder() {
    let of = |facts: &ViewMenuFacts| {
        let items = korean(facts);
        let modes = sub(&items, "보기 방식")[9..12].to_vec();
        let last = sub(&items, "보기 방식")[14..].to_vec();
        let sorts = titles(sub(&items, "정렬")).contains(&"경로");
        (modes, last, sorts)
    };
    let (modes, last, sorts) = of(&ViewMenuFacts::default());
    assert_eq!(
        titles(&modes),
        ["하위 파일 모아 보기", "폴더도 보기", "폴더별로 묶기"]
    );
    assert_eq!(modes[0].id.as_str(), "command:flat-view;done");
    assert_eq!(modes[0].shortcut, "<flat-view>");
    assert_eq!((modes[0].enabled, modes[0].checked), (true, Some(false)));
    assert_eq!(modes[1].id.as_str(), "view:deep-folders;done");
    assert_eq!(modes[2].id.as_str(), "view:deep-by-folder;done");
    assert!(
        !modes[1].enabled && !modes[2].enabled,
        "only of a flat view"
    );
    assert_eq!(titles(&last), ["하위 폴더에 적용", "기본값으로 되돌리기"]);
    assert!(last[0].enabled);
    assert!(!sorts, "every item of a folder has one path");

    let (modes, last, sorts) = of(&ViewMenuFacts {
        deep: true,
        deep_flat: true,
        deep_folders: true,
        ..ViewMenuFacts::default()
    });
    assert_eq!(modes[0].checked, Some(true));
    assert_eq!((modes[1].enabled, modes[1].checked), (true, Some(true)));
    assert_eq!((modes[2].enabled, modes[2].checked), (true, Some(false)));
    assert!(!last[0].enabled, "the view of the list is not the folder's");
    assert!(sorts);

    // By folder the folders do show: there is nothing to choose about them.
    let (modes, _, _) = of(&ViewMenuFacts {
        deep: true,
        deep_flat: true,
        deep_by_folder: true,
        ..ViewMenuFacts::default()
    });
    assert!(!modes[1].enabled);
    assert_eq!((modes[2].enabled, modes[2].checked), (true, Some(true)));

    // The trash has no folders below it.
    let (modes, _, _) = of(&ViewMenuFacts {
        place: 1,
        ..ViewMenuFacts::default()
    });
    assert!(!modes[0].enabled && !modes[1].enabled);
}

/// The 보기 menu's items, their order, their marks and what they do, as the menu Slint drew had
/// them.
#[test]
fn the_view_menu_has_its_items_in_their_order() {
    let facts = ViewMenuFacts {
        mode: 3,
        sort_key: 2,
        then_key: 1,
        then_ascending: false,
        columns: vec!["크기".into(), "수정한 날짜".into()],
        ..ViewMenuFacts::default()
    };
    let items = korean(&facts);
    assert_eq!(
        titles(&items),
        [
            "보기 방식",
            "정렬",
            "열",
            "-",
            "테마",
            "-",
            "숨김 파일 보기",
            "파일 확장자 보기",
            "툴바",
            "폴더 트리",
            "미리 보기 패널",
            "작업 패널",
            "-",
            "배치",
            "-",
            "탭",
            "경로 복사",
            "설정",
        ]
    );
    // The keys at the right, the marks of the switches on.
    let hidden = &items[6];
    assert_eq!(hidden.shortcut, "<toggle-hidden>");
    assert_eq!(hidden.checked, Some(false));
    assert_eq!(hidden.id.as_str(), "command:toggle-hidden");
    assert_eq!(checked(&items), ["파일 확장자 보기", "툴바"]);

    let modes = sub(&items, "보기 방식");
    assert_eq!(checked(modes), ["보통 아이콘"]);
    assert_eq!(modes[3].shortcut, "<view-medium-icons>");
    assert_eq!(modes[3].id.as_str(), "command:view-medium-icons;done");
    assert_eq!(modes.len(), 16);
    // 썸네일 크기 조절 only in 썸네일, and without giving the keys back to the panes.
    assert!(!modes[13].enabled);
    assert_eq!(modes[13].id.as_str(), "view:focus-size");

    let sort = sub(&items, "정렬");
    assert_eq!(
        titles(sort),
        [
            "이름",
            "크기",
            "수정한 날짜",
            "만든 날짜",
            "접근한 날짜",
            "종류",
            "확장자",
            "라벨",
            "태그",
            "파일 정보",
            "-",
            "오름차순",
            "내림차순",
            "-",
            "2차 정렬",
            "폴더 먼저",
        ]
    );
    assert_eq!(checked(sort), ["수정한 날짜", "오름차순", "폴더 먼저"]);
    assert_eq!(sort[2].id.as_str(), "sort:2;done");
    let then = sub(sort, "2차 정렬");
    assert_eq!(checked(then), ["크기", "내림차순"]);
    // The first key is not a second one.
    assert!(!then[3].enabled);
    assert_eq!(then[2].id.as_str(), "then:1;done");

    let columns = sub(&items, "열");
    assert_eq!(checked(columns).len(), 10);
    let order = sub(columns, "열 순서");
    assert_eq!(titles(order), ["크기", "수정한 날짜"]);
    assert_eq!(order[0].children().map(<[MenuItem]>::len), Some(2));
    assert!(!order[0].children().expect("moves")[0].enabled);
    assert_eq!(
        order[1].children().expect("moves")[0].id.as_str(),
        "move-column:1:0;done"
    );

    let paths = sub(&items, "경로 복사");
    assert_eq!(paths.len(), PATH_FORMS.len());
    assert!(paths.iter().all(|item| item.shortcut.is_empty()));
    let keyed = korean(&ViewMenuFacts {
        copy_path_form: 2,
        ..ViewMenuFacts::default()
    });
    let paths = sub(&keyed, "경로 복사");
    assert_eq!(paths[2].shortcut, "<copy-path>");
    assert_eq!(paths[2].id.as_str(), "command:copy-path-2;done");
}

/// 테마 of the 보기 menu, with 빛의 테마 and 내 테마 in it.
#[test]
fn the_view_menu_s_themes_are_in_their_order() {
    let items = korean(&ViewMenuFacts::default());
    let themes = sub(&items, "테마");
    assert_eq!(themes.len(), 21);
    let own = sub(themes, "내 테마");
    assert_eq!(
        titles(own),
        [
            "내 테마 쓰기",
            "-",
            "선택한 파일을 내 테마로 쓰기",
            "지금 테마를 이 폴더에 파일로 저장",
        ]
    );
    assert!(own.iter().all(|item| !item.enabled || item.is_separator()));
    assert_eq!(checked(themes).len(), 4);
    let lights = sub(themes, "빛의 테마");
    assert_eq!(
        titles(lights),
        [
            "빛 (시스템에 맞춤)",
            "-",
            "오로라 (어두움)",
            "심해 (어두움)",
            "노을 (어두움)",
            "반딧불 (어두움)",
            "-",
            "홀로그램 (밝음)",
            "이슬 (밝음)",
            "달빛 (밝음)",
            "새벽 (밝음)",
            "-",
            "움직임: 흐르게",
            "움직임: 잔잔하게",
            "움직임: 멈춤",
        ]
    );
}

/// What is in the files is in a menu of its own: among the columns, the orders and the second ones.
#[test]
fn the_view_menu_has_what_is_in_the_files_in_a_menu_of_its_own() {
    let items = korean(&ViewMenuFacts {
        sort_key: Column::Artist.number(),
        then_key: Column::Album.number(),
        columns: vec!["크기".into(), "가수".into()],
        ..ViewMenuFacts::default()
    });
    let sort = sub(&items, "정렬");
    let orders = sub(sort, "파일 정보");
    let seconds = sub(sub(sort, "2차 정렬"), "파일 정보");
    for told in [orders, seconds, sub(sub(&items, "열"), "파일 정보")] {
        assert_eq!(
            titles(told),
            [
                "이미지 크기",
                "촬영한 날짜",
                "재생 시간",
                "가수",
                "앨범",
                "PDF 쪽수"
            ]
        );
    }
    assert_eq!(checked(orders), ["가수"]);
    assert_eq!(orders[3].id.as_str(), "sort:14;done");
    assert_eq!(checked(seconds), ["앨범"]);
    assert!(!seconds[3].enabled, "the first key is not a second one");
}

/// 탐색기로 열기 is the last of 탭 where the system has a file manager of its own, off in the trash
/// and 내 PC. The menu itself is as long as without it: another line would not fit the smallest
/// window (`the_view_menu_fits_the_smallest_window_in_both_languages` in `tests/ui_smoke.rs`).
#[test]
fn the_view_menu_opens_the_pane_s_folder_in_the_system_s_file_manager() {
    let of = |place, system_files| {
        korean(&ViewMenuFacts {
            place,
            system_files,
            ..ViewMenuFacts::default()
        })
    };
    let last = |place| {
        let tab = sub(&of(place, true), "탭").to_vec();
        tab.last().expect("an item").clone()
    };
    let item = last(0);
    let title = if cfg!(target_os = "macos") {
        "Finder에서 열기"
    } else {
        "탐색기로 열기"
    };
    assert_eq!(item.title, title);
    assert_eq!(item.id.as_str(), "command:folder-system-files;done");
    assert!(item.enabled && item.shortcut.is_empty());
    for place in [1, 2] {
        assert!(!last(place).enabled, "place {place}");
    }
    let without = of(0, false);
    assert_eq!(of(0, true).len(), without.len());
    assert!(sub(&without, "탭").iter().all(|item| item.title != title));
}

/// The names of an archive are read in another encoding from 보기 방식, and 설정 has how archives
/// open. The menu itself is as long as in a folder.
#[test]
fn the_view_menu_has_the_encodings_in_an_archive_and_how_archives_open() {
    let folder = korean(&ViewMenuFacts::default());
    let archive = korean(&ViewMenuFacts {
        encoding: Some(NameEncoding::Japanese),
        ..ViewMenuFacts::default()
    });
    assert_eq!(titles(&folder), titles(&archive));
    let modes = sub(&archive, "보기 방식");
    let encodings = sub(modes, "이름 인코딩");
    assert_eq!(checked(encodings), ["일본어 (Shift_JIS)"]);
    assert_eq!(
        encodings[2].id.as_str(),
        "command:encoding-korean;done",
        "{:?}",
        titles(encodings)
    );
    let names = titles(sub(&folder, "보기 방식"));
    assert!(!names.contains(&"이름 인코딩"), "{names:?}");

    let archives = |archives| {
        let facts = ViewMenuFacts {
            archives,
            ..ViewMenuFacts::default()
        };
        let items = korean(&facts);
        let items = sub(sub(&items, "설정"), "압축 파일");
        assert_eq!(
            titles(items),
            [
                "폴더처럼 열기",
                "-",
                "macOS 정보 파일 숨기기",
                "풀어진 한글 이름 합치기"
            ]
        );
        items.iter().map(|item| item.checked).collect::<Vec<_>>()
    };
    let settings = ArchiveSettings {
        open_here: false,
        hide_mac_files: true,
        compose_names: false,
        ..ArchiveSettings::default()
    };
    assert_eq!(
        archives(settings),
        [Some(false), None, Some(true), Some(false)]
    );
}

/// The trash sorts and shows its own columns; 내 PC has no view mode or order to choose.
/// The collections are reached without the sidebar, which can be hidden: each by its name, and a new
/// one. In one, what concerns a folder alone is off.
#[test]
fn the_view_menu_has_the_collections() {
    let with = korean(&ViewMenuFacts {
        collections: vec!["여행".into(), "a;b".into()],
        ..ViewMenuFacts::default()
    });
    let ways = sub(sub(&with, "폴더 트리"), "모음");
    assert_eq!(titles(ways), ["여행", "a;b", "-", "새 모음…"]);
    let ids: Vec<&str> = [0, 1, 3].map(|at| ways[at].id.as_str()).to_vec();
    assert_eq!(
        ids,
        [
            "collection:여행;done",
            "collection:a;b;done",
            "command:new-collection"
        ]
    );
    let none = korean(&ViewMenuFacts::default());
    assert_eq!(titles(sub(sub(&none, "폴더 트리"), "모음")), ["새 모음…"]);

    let shown = korean(&ViewMenuFacts {
        place: 3,
        ..ViewMenuFacts::default()
    });
    let folder = korean(&ViewMenuFacts::default());
    assert!(shown[0].enabled && shown[1].enabled && shown[2].enabled);
    assert_eq!(sub(&shown, "열"), sub(&folder, "열"));
}

#[test]
fn the_view_menu_follows_the_place_the_pane_shows() {
    let trash = korean(&ViewMenuFacts {
        place: 1,
        sort_key: 10,
        ..ViewMenuFacts::default()
    });
    assert_eq!(
        titles(sub(&trash, "정렬"))[..6],
        ["이름", "크기", "종류", "확장자", "원래 위치", "삭제한 날짜"]
    );
    assert_eq!(
        titles(sub(&trash, "열")),
        [
            "원래 위치",
            "삭제한 날짜",
            "크기",
            "종류",
            "확장자",
            "-",
            "열 순서",
            "모든 열 너비 맞추기"
        ]
    );
    let pc = korean(&ViewMenuFacts {
        place: 2,
        mode: 7,
        ..ViewMenuFacts::default()
    });
    assert!(!pc[0].enabled && !pc[1].enabled && !pc[2].enabled);
    // 설정's switches as the window has them, and the way out of the app.
    let settings = korean(&ViewMenuFacts {
        system_menu_offered: true,
        removal_offer: 1,
        remove_app_title: "앱 완전 삭제…".into(),
        long_press: false,
        ..ViewMenuFacts::default()
    });
    let settings = sub(&settings, "설정");
    assert_eq!(
        settings.last().map(|item| item.title.as_str()),
        Some("앱 완전 삭제…")
    );
    assert!(settings[settings.len() - 2].is_separator());
    // The times of a long press that opens nothing cannot be chosen.
    let press = sub(settings, "길게 누르기");
    assert_eq!(press[0].checked, Some(false));
    let times: Vec<_> = press[2..].iter().map(|item| item.enabled).collect();
    assert_eq!(times, [false; 4]);
}

/// Every word the 보기 menu asks for is one the window has.
#[test]
fn the_view_menu_s_words_are_the_window_s() {
    let words = view_menu_words();
    assert!(words.len() > 80, "{}", words.len());
    let window: Vec<&str> = crate::ui_bridge::tr_keys().collect();
    for word in &words {
        assert!(window.contains(&word.as_str()), "{word}");
    }
    for key in [
        "view-sort",
        "column-modified",
        "column-original",
        "path-form-full",
        "view-language-en",
    ] {
        assert!(words.iter().any(|word| word == key), "{key}");
    }
}

/// 탐색기 대체 (실험적) is in 설정 only where the system offers it (Windows, WINX-01): 켜기,
/// Win+E도, 탈출 키 ▸ and Win+E로 열 곳 ▸, each as the settings have it. A portable copy, or one
/// without its launcher, has the group off and says why in one line; a change under way has the
/// items wait.
#[test]
fn the_explorer_replacement_is_offered_where_it_can_be() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let settings_title = word("view-settings");
    let group = word("view-winx");
    let elsewhere = korean(&ViewMenuFacts::default());
    assert!(
        sub(&elsewhere, &settings_title)
            .iter()
            .all(|item| item.title != group)
    );
    let shown = |winx: WinxFacts| {
        let facts = ViewMenuFacts {
            winx: Some(winx),
            ..ViewMenuFacts::default()
        };
        sub(sub(&korean(&facts), &settings_title), &group).to_vec()
    };
    let ready = shown(WinxFacts {
        on: true,
        escape: 2,
        win_e_opens: 1,
        ..WinxFacts::default()
    });
    let titles: Vec<&str> = ready.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            word("view-winx-on"),
            word("view-winx-win-e"),
            word("view-winx-escape"),
            word("view-winx-win-e-opens"),
        ]
    );
    assert!(ready.iter().all(|item| item.enabled));
    assert_eq!(
        (ready[0].checked, ready[1].checked),
        (Some(true), Some(false))
    );
    assert_eq!(
        checked(ready[2].children().expect("the keys")),
        [word("view-winx-escape-alt")]
    );
    assert_eq!(
        checked(ready[3].children().expect("the places")),
        [word("view-winx-win-e-this-pc")]
    );
    for (blocked, why) in [(1, "view-winx-portable"), (2, "view-winx-no-launcher")] {
        let off = shown(WinxFacts {
            blocked,
            ..WinxFacts::default()
        });
        assert!(
            off.iter()
                .filter(|item| !item.is_separator())
                .all(|item| !item.enabled),
            "{off:?}"
        );
        let last = off.last().expect("a line");
        assert_eq!(last.title, word(why));
        assert!(off[off.len() - 2].is_separator());
    }
    let busy = shown(WinxFacts {
        busy: true,
        ..WinxFacts::default()
    });
    assert_eq!(busy.len(), 4);
    assert!(busy.iter().all(|item| !item.enabled));
}

/// 로그인할 때 시작하고 트레이에 남기 is in 설정 only where the system offers it (WINX-04, MACX-06),
/// checked as the setting is. A copy of the app that cannot shows it off with the reason in its
/// title, and a change under way has it wait.
#[test]
fn the_start_at_sign_in_is_offered_where_it_can_be() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let settings_title = word("view-settings");
    let shown = |resident: Option<ResidentFacts>| {
        let facts = ViewMenuFacts {
            resident,
            ..ViewMenuFacts::default()
        };
        sub(&korean(&facts), &settings_title)
            .iter()
            .find(|item| item.id.as_str().starts_with("resident"))
            .cloned()
    };
    assert_eq!(shown(None), None);
    let on = shown(Some(ResidentFacts {
        on: true,
        ..ResidentFacts::default()
    }))
    .expect("the item");
    assert_eq!(
        (on.id.as_str(), on.title.as_str(), on.checked, on.enabled),
        (
            "resident;done",
            word("view-resident").as_str(),
            Some(true),
            true
        )
    );
    let busy = shown(Some(ResidentFacts {
        busy: true,
        ..ResidentFacts::default()
    }))
    .expect("the item");
    assert_eq!((busy.checked, busy.enabled), (Some(false), false));
    let blocked = shown(Some(ResidentFacts {
        blocked: true,
        on: true,
        ..ResidentFacts::default()
    }))
    .expect("the item");
    assert_eq!(blocked.title, word("view-resident-blocked"));
    assert_eq!((blocked.checked, blocked.enabled), (Some(false), false));
}

/// 다른 앱의 'Finder에서 보기'를 여기서 열기 is in 설정 only where the system has a file viewer to
/// choose (macOS, MACX-01), checked as the setting is. An app the system would not find again
/// shows it off with the reason in its title, and a change under way has it wait.
#[test]
fn the_file_viewer_is_offered_where_it_can_be() {
    let ko = Localizer::new(Lang::Ko);
    let settings_title = ko.text("view-settings", &[]);
    let shown = |viewer: Option<ViewerFacts>| {
        let facts = ViewMenuFacts {
            viewer,
            ..ViewMenuFacts::default()
        };
        sub(&korean(&facts), &settings_title)
            .iter()
            .find(|item| item.id.as_str().starts_with("viewer"))
            .map(|item| (item.title.clone(), item.checked, item.enabled))
    };
    let title = "다른 앱의 'Finder에서 보기'를 여기서 열기".to_owned();
    let facts = |blocked, busy, on| Some(ViewerFacts { blocked, busy, on });
    assert_eq!(shown(None), None);
    assert_eq!(
        shown(facts(false, false, true)),
        Some((title.clone(), Some(true), true))
    );
    assert_eq!(
        shown(facts(false, true, false)),
        Some((title, Some(false), false))
    );
    assert_eq!(
        shown(facts(true, false, true)),
        Some((
            ko.text("view-file-viewer-not-installed", &[]),
            Some(false),
            false
        ))
    );
}

/// 업데이트 is in 설정 wherever the app checks for a newer version (PRD 4.3): 자동으로 확인 as
/// the settings have it, and 지금 확인, which waits while a check or a download is under way. In
/// English: Updates ▸ Check Automatically, Check Now.
#[test]
fn the_check_for_updates_is_in_the_settings() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let settings_title = word("view-settings");
    let group = word("view-update");
    assert_eq!(group, "업데이트");
    let without = korean(&ViewMenuFacts::default());
    assert!(
        sub(&without, &settings_title)
            .iter()
            .all(|item| item.title != group)
    );
    let shown = |update: UpdateFacts| {
        let facts = ViewMenuFacts {
            update: Some(update),
            ..ViewMenuFacts::default()
        };
        sub(sub(&korean(&facts), &settings_title), &group).to_vec()
    };
    let idle = shown(UpdateFacts {
        auto: true,
        busy: false,
    });
    let titles: Vec<&str> = idle.iter().map(|item| item.title.as_str()).collect();
    assert_eq!(titles, ["자동으로 확인", "지금 확인"]);
    let ids: Vec<&str> = idle.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["update:auto;done", "update:now;done"]);
    assert_eq!((idle[0].checked, idle[1].checked), (Some(true), None));
    assert!(idle.iter().all(|item| item.enabled));

    let busy = shown(UpdateFacts {
        auto: false,
        busy: true,
    });
    assert_eq!(busy[0].checked, Some(false));
    assert!(busy[0].enabled, "자동으로 확인 does not wait");
    assert!(!busy[1].enabled, "지금 확인 waits");

    let en = Localizer::new(Lang::En);
    let english = |key: &str| en.text(key, &[]);
    assert_eq!(
        [
            english("view-update"),
            english("view-update-auto"),
            english("view-update-now")
        ],
        ["Updates", "Check Automatically", "Check Now"]
    );
}

/// 기본 탐색기를 … 되돌리기 is in 설정 where the app can take the place of the system's file manager,
/// by its own name and not inside the group that turns it on. It is free whatever the setting says,
/// also without the launcher or in an app that macOS would not find again; a portable copy, which
/// never changes the system, does not have it, and a change under way has it wait.
#[test]
fn the_way_back_to_the_systems_explorer_is_in_the_settings() {
    let ko = Localizer::new(Lang::Ko);
    let settings_title = ko.text("view-settings", &[]);
    let shown = |winx: Option<WinxFacts>, viewer: Option<ViewerFacts>| {
        let facts = ViewMenuFacts {
            winx,
            viewer,
            ..ViewMenuFacts::default()
        };
        sub(&korean(&facts), &settings_title)
            .iter()
            .find(|item| item.id.as_str() == "system-explorer;done")
            .map(|item| (item.title.clone(), item.checked, item.enabled))
    };
    let item = |enabled| Some((ko.text("view-system-explorer", &[]), None, enabled));
    assert_eq!(shown(None, None), None);
    for (blocked, on) in [(0, true), (0, false), (2, true), (2, false)] {
        let winx = |busy| WinxFacts {
            blocked,
            busy,
            on,
            ..WinxFacts::default()
        };
        assert_eq!(shown(Some(winx(false)), None), item(true));
        assert_eq!(shown(Some(winx(true)), None), item(false));
        let viewer = |busy| ViewerFacts {
            blocked: blocked != 0,
            busy,
            on,
        };
        assert_eq!(shown(None, Some(viewer(false))), item(true));
        assert_eq!(shown(None, Some(viewer(true))), item(false));
    }
    let portable = WinxFacts {
        blocked: 1,
        on: true,
        ..WinxFacts::default()
    };
    assert_eq!(shown(Some(portable), None), None);
}

/// A replacement that is on stays free to turn off without its launcher (rf-open.exe gone):
/// turning off needs none. Only 켜기 is free then; a portable copy, or a change under way, has
/// every item wait.
#[test]
fn the_explorer_replacement_turns_off_without_its_launcher() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let settings_title = word("view-settings");
    let group = word("view-winx");
    let shown = |winx: WinxFacts| {
        let facts = ViewMenuFacts {
            winx: Some(winx),
            ..ViewMenuFacts::default()
        };
        sub(sub(&korean(&facts), &settings_title), &group).to_vec()
    };
    // On with no launcher: only 켜기 is free, to turn it off.
    let stranded = shown(WinxFacts {
        blocked: 2,
        on: true,
        ..WinxFacts::default()
    });
    assert_eq!(
        stranded
            .iter()
            .filter(|item| !item.is_separator())
            .map(|item| item.enabled)
            .collect::<Vec<_>>(),
        [true, false, false, false, false]
    );
    assert_eq!(stranded[0].checked, Some(true));
    let portable_on = shown(WinxFacts {
        blocked: 1,
        on: true,
        ..WinxFacts::default()
    });
    assert!(
        portable_on
            .iter()
            .filter(|item| !item.is_separator())
            .all(|item| !item.enabled)
    );
    let busy = shown(WinxFacts {
        busy: true,
        on: true,
        blocked: 2,
        ..WinxFacts::default()
    });
    assert!(
        busy.iter()
            .filter(|item| !item.is_separator())
            .all(|item| !item.enabled)
    );
}
