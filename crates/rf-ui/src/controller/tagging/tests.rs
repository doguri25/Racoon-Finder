use i_slint_backend_testing::ElementHandle;
use rf_core::{Entry, EntryKind, Os};
use slint::{ComponentHandle as _, Model as _};

use super::super::Controller;
use super::super::testkit::Bench;
use crate::i18n::{Lang, Localizer};
use crate::keys::Mods;
use crate::loader::LoadEvent;
use crate::state::{AppState, LEFT, StickerAsk};
use crate::stickers::Label;
use crate::stickers::tests::tag;
use crate::windows::with_window;
use crate::{DialogKind, MainWindow, MenuRowView, TagAct, ui_bridge};

fn entries(names: &[&str]) -> Vec<Entry> {
    let each = names.iter().map(|name| Entry::new(name, EntryKind::File));
    each.collect()
}

/// A window over a folder with the files `names`, whose first one is chosen.
fn bench(dir: &tempfile::TempDir, names: &[&str]) -> Bench {
    i_slint_backend_testing::init_no_event_loop();
    let dir = dir.path();
    let bench = Bench::new(dir, dir, dir, &entries(names), (1280.0, 800.0));
    bench
        .controller()
        .update(|state| state.click_row(LEFT, 0, false, false));
    bench
}

fn ask(c: &Controller, ask: StickerAsk) {
    c.update(|state| state.sticker_ask(LEFT, ask));
}

/// The left pane of `window`, a second one, lists the files `names`.
fn list(window: &MainWindow, names: &[&str]) {
    with_window(window, |c| {
        c.update(|state| {
            let generation = state.tab(LEFT).generation();
            state.loaded(LoadEvent::Listed {
                generation,
                entries: entries(names),
            });
            Vec::new()
        });
    });
}

/// What the rows of the left list of `window` wear, as a screen reader hears it.
fn rows(window: &MainWindow) -> Vec<String> {
    let rows = window.get_left_pane().rows;
    rows.iter().map(|row| row.worn.to_string()).collect()
}

/// The key of a label gives it and the next press takes it off; held down it does not go on with that.
#[test]
fn a_held_key_labels_once() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir, &["a.txt"]);
    let c = bench.controller();
    // Ctrl, which is ⌃ on macOS, where ⌘ comes as `ctrl`.
    let on_mac = Os::CURRENT == Os::MacOs;
    let mods = Mods {
        ctrl: !on_mac,
        meta: on_mac,
        ..Mods::NONE
    };
    assert!(c.key("1", mods, false));
    for _ in 0..3 {
        assert!(c.key("1", mods, true), "the key is used all the same");
        assert_eq!(rows(&bench.window), ["라벨 빨강"]);
    }
    assert!(c.key("1", mods, false));
    assert_eq!(rows(&bench.window), [""]);
    bench.finish();
}

/// What one window gives shows in the others at once, and any of them undoes it.
#[test]
fn a_label_shows_in_every_window() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir, &["a.txt", "b.txt"]);
    let beside = bench.beside();
    let other = &beside.window;
    let c = bench.controller();
    list(other, &["a.txt", "b.txt"]);
    ask(c, StickerAsk::Label(Some(Label::Red)));
    ask(c, StickerAsk::Tag(tag("여행")));
    assert_eq!(rows(&bench.window), ["라벨 빨강, 태그 여행", ""]);
    assert_eq!(rows(other), ["라벨 빨강, 태그 여행", ""]);
    with_window(other, |other| {
        other.update(AppState::undo);
        other.update(AppState::undo);
    });
    assert_eq!(rows(&bench.window), ["", ""]);
    bench.finish();
}

/// The window of the tags has what was typed in it, and the keys stay where they are while it changes; each
/// time it opens it is another one.
#[test]
fn the_tag_window_shows_what_it_was_told() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir, &["a.txt"]);
    let (c, window) = (bench.controller(), &bench.window);
    ask(c, StickerAsk::EditTags);
    assert_eq!(window.get_dialog(), DialogKind::Tags);
    let first = window.get_tags_view();
    assert_eq!(first.items, "a.txt");
    window.invoke_tags_edited("여행".into());
    window.invoke_tags_act(TagAct::Add, 0);
    let now = window.get_tags_view();
    assert_eq!(now.serial, first.serial, "the keys stay");
    assert_ne!(now.takes, first.takes, "the field is emptied");
    let chips: Vec<_> = now
        .chips
        .iter()
        .map(|chip| (chip.text.to_string(), chip.says.to_string()))
        .collect();
    assert_eq!(chips, [("여행".to_owned(), "태그 여행".to_owned())]);
    window.invoke_tags_accepted();
    assert_eq!(window.get_dialog(), DialogKind::None);
    assert_eq!(rows(window), ["태그 여행"]);
    ask(c, StickerAsk::EditTags);
    assert_ne!(window.get_tags_view().serial, first.serial);
    window.invoke_dialog_cancelled();

    ask(c, StickerAsk::NameLabels);
    assert_eq!(window.get_dialog(), DialogKind::LabelNames);
    let first = window.get_label_names_view();
    assert_eq!(first.texts.iter().collect::<Vec<_>>(), [""; 7]);
    window.invoke_label_name_edited(0, "가".repeat(31).into());
    let now = window.get_label_names_view();
    assert_eq!(now.serial, first.serial);
    assert!(!now.problem.is_empty());
    assert_eq!(now.wrong.iter().filter(|wrong| *wrong).count(), 1);
    window.invoke_label_names_accepted();
    assert_eq!(window.get_dialog(), DialogKind::LabelNames, "it stays");
    window.invoke_label_name_edited(0, "중요".into());
    window.invoke_label_names_accepted();
    assert_eq!(window.get_dialog(), DialogKind::None);
    ask(c, StickerAsk::Label(Some(Label::Red)));
    assert_eq!(rows(window), ["라벨 중요, 태그 여행"]);
    bench.finish();
}

/// The item menu of a file has the seven colors with their keys; in the smallest window at the largest look,
/// 라벨과 태그 ▸ with the most lines that it gets lies in the window, in both languages, and what is chosen
/// there is given.
#[test]
fn the_item_menu_fits_the_smallest_window() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir, &["a.txt"]);
    // A menu asks the controller of its window, which has to be one of the app's.
    let beside = bench.beside();
    let window = &beside.window;
    list(window, &["a.txt"]);
    with_window(window, |c| {
        c.update(|state| state.click_row(LEFT, 0, false, false));
        let long = ["가", "나"].map(|letter| letter.repeat(50));
        let words = ["여행", "바다", "산"].map(str::to_owned);
        for text in words.iter().chain(&long) {
            ask(c, StickerAsk::Tag(tag(text)));
        }
    });
    window
        .window()
        .set_size(slint::LogicalSize::new(900.0, 560.0));
    window.set_density(2);
    window.set_font_scale(130);
    slint::platform::update_timers_and_animations();
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(window, &words);
        assert!(window.invoke_app_menu_wanted("row:0".into()));
        let rows = |level: usize| -> Vec<MenuRowView> {
            let level = window.get_app_menu_levels().row_data(level);
            level.expect("the menu").rows.iter().collect()
        };
        let title = words.text("command-stickers", &[]);
        let sub = rows(0).iter().position(|row| row.title == title);
        let sub = i32::try_from(sub.expect("the item")).expect("a number");
        window.invoke_app_menu_clicked(0, sub);
        slint::platform::update_timers_and_animations();
        let lines = rows(1);
        assert_eq!(lines.len(), 17, "{lang:?}");
        let swatches: Vec<i32> = lines.iter().map(|row| row.swatch).collect();
        assert_eq!(swatches[..8], [1, 2, 3, 4, 5, 6, 7, 0]);
        assert!(lines[..8].iter().all(|row| !row.shortcut.is_empty()));
        let checked = lines.iter().filter(|row| row.checked).count();
        let has = 5 + usize::from(lang == Lang::En);
        assert_eq!(
            checked, has,
            "{lang:?}: its tags, and the label of the first round"
        );
        let panels = ElementHandle::find_by_element_type_name(window, "MenuFrame");
        for panel in panels.filter(|panel| panel.size().height > 0.0) {
            let (at, size) = (panel.absolute_position(), panel.size());
            let (right, end) = (at.x + size.width, at.y + size.height);
            let within = at.x >= 0.0 && at.y >= 0.0 && right <= 900.0 && end <= 560.0;
            assert!(within, "{lang:?}: {at:?} {size:?}");
        }
        // The green one comes, and goes again with the second language.
        window.invoke_app_menu_clicked(1, 3);
        slint::platform::update_timers_and_animations();
        let all = bench.controller().stickers.all();
        let green = all.used().label(Label::Green);
        assert_eq!(green, usize::from(lang == Lang::Ko));
    }
    bench.finish();
}

/// The search window asks for a label from a menu that has the names the user gave them, and offers the tags in
/// use while one is typed (META-01, META-02).
#[test]
fn the_search_window_asks_for_labels_and_tags() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir, &["a.txt"]);
    // A menu asks the controller of its window, which has to be one of the app's.
    let beside = bench.beside();
    let window = &beside.window;
    list(window, &["a.txt"]);
    let c = bench.controller();
    ask(c, StickerAsk::Tag(tag("여행")));
    ask(c, StickerAsk::NameLabels);
    bench.window.invoke_label_name_edited(0, "중요".into());
    bench.window.invoke_label_names_accepted();

    let menu = || {
        assert!(window.invoke_app_menu_wanted("search-labels".into()));
        let level = window.get_app_menu_levels().row_data(0);
        let rows = level.expect("the menu").rows;
        rows.iter().collect::<Vec<MenuRowView>>()
    };
    with_window(window, |c| c.command("search"));
    assert_eq!(window.get_dialog(), DialogKind::Search);
    let serial = window.get_search_view().serial;
    let rows = menu();
    let swatches: Vec<i32> = rows.iter().map(|row| row.swatch).collect();
    assert_eq!(swatches, [0, 0, 0, 1, 2, 3, 4, 5, 6, 7]);
    let checked = |rows: &[MenuRowView]| rows.iter().position(|row| row.checked);
    assert_eq!((rows[3].title.as_str(), checked(&rows)), ("중요", Some(0)));
    window.invoke_app_menu_clicked(0, 3);
    let view = window.get_search_view();
    assert_eq!((view.label, view.label_color), (2, 1));
    assert_eq!((view.label_name.as_str(), view.ok_enabled), ("중요", true));
    assert_eq!(checked(&menu()), Some(3));
    window.invoke_app_menu_clicked(0, 0);
    let view = window.get_search_view();
    assert_eq!(
        (view.label, view.label_color, view.ok_enabled),
        (0, 0, false)
    );

    // The letters of an input method count, and the window has the same fields all the while.
    window.invoke_search_composed("여".into(), 0);
    window.invoke_search_chosen("offer-down".into(), 0);
    let view = window.get_search_view();
    assert_eq!(view.offers.iter().collect::<Vec<_>>(), ["여행"]);
    window.invoke_search_edited(8, "여".into());
    window.invoke_search_chosen("offer-take".into(), 0);
    let view = window.get_search_view();
    assert_eq!((view.tags.as_str(), view.tags_taken), ("여행", 1));
    assert_eq!((view.offers.iter().count(), view.serial), (0, serial));
    assert!(view.ok_enabled);
    bench.finish();
}
