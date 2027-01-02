//! The language changes at once, in every window (I18N-01's P1 part).
//!
//! The only tests that change the language of their run ([`i18n::switch`]): a binary of their
//! own, so a process of its own, while every other test speaks Korean (a test in `i18n.rs`
//! checks that no other test switches). The language is the process's, so the tests here take
//! turns ([`turn`]), and each starts in Korean.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, ElementRoot};
use rf_core::{Entry, EntryKind, VPath};
use rf_platform::RootKind;
use rf_ui::controller::testkit::Bench;
use rf_ui::i18n::{self, Arg, Lang, Localizer};
use rf_ui::places::{self, Place, PlaceKind};
use rf_ui::settings::LanguageChoice;
use rf_ui::ui_bridge::{self, tr_keys};
use rf_ui::{MainWindow, PhotoAct, Tr};
use slint::platform::{Key, WindowEvent};
use slint::{ComponentHandle, Model, SharedString};
use tempfile::TempDir;

/// Each test holds this while it runs: the language of the run is the process's, and the
/// harness runs the tests side by side.
static TURN: Mutex<()> = Mutex::new(());

/// The turn of the test that calls it, in Korean.
fn turn() -> MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    i18n::switch(Lang::Ko);
    turn
}

/// [`i18n::t`] and [`i18n::t_static`] speak the language the run switched to, and the number of
/// the switches goes up with each change; a word made before a switch stays as it was made, and
/// the same word in the first language is the same text again.
#[test]
fn the_words_follow_the_language_of_the_run() {
    let _turn = turn();
    let english = Localizer::new(Lang::En);
    let korean = Localizer::new(Lang::Ko);
    let start = i18n::generation();
    let ok = i18n::t_static("common-ok");
    assert_eq!(ok, korean.text("common-ok", &[]));

    assert!(i18n::switch(Lang::En));
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(i18n::generation(), start + 1);
    assert_eq!(
        i18n::t("place-trash", &[]),
        english.text("place-trash", &[])
    );
    assert_eq!(i18n::t_static("common-ok"), "OK");
    assert_eq!(ok, korean.text("common-ok", &[]), "made before, kept");
    // The same language again changes nothing.
    assert!(!i18n::switch(Lang::En));
    assert_eq!(i18n::generation(), start + 1);
    // `init` is for the start: after a switch it changes nothing.
    i18n::init(Lang::Ko);
    assert_eq!(i18n::lang(), Lang::En);

    assert!(i18n::switch(Lang::Ko));
    assert_eq!(i18n::generation(), start + 2);
    assert_eq!(i18n::t("place-trash", &[]), "휴지통");
    assert!(std::ptr::eq(i18n::t_static("common-ok"), ok));
}

/// The numbers of 보기 ▸ 테마's languages (`MainWindow.language-chosen`).
const KOREAN: i32 = 1;
const ENGLISH: i32 = 2;

/// A temporary folder with `left`, which holds `x.txt`, and an empty `right`, and the bench's
/// window over them (1280 by 800), in Korean.
fn bench() -> (Bench, TempDir) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().expect("a temporary folder");
    let (left, right) = (dir.path().join("left"), dir.path().join("right"));
    std::fs::create_dir(&left).expect("a folder");
    std::fs::create_dir(&right).expect("a folder");
    std::fs::write(left.join("x.txt"), b"xxxx").expect("a file");
    let mut file = Entry::new("x.txt", EntryKind::File);
    file.size = 4;
    let bench = Bench::new(dir.path(), &left, &right, &[file], (1280.0, 800.0));
    (bench, dir)
}

/// Every word of `window`'s `Tr` is the one `words` has for its key.
fn all_said<'a, W>(window: &'a W, words: &Localizer, of: &str)
where
    Tr<'a>: slint::Global<'a, W>,
{
    let shown = ui_bridge::spoken(window);
    assert_eq!(shown.len(), tr_keys().count(), "{of}");
    for (key, text) in shown {
        assert_eq!(text.as_str(), words.text(key, &[]), "{of}: {key}");
    }
}

/// `key` with `args` in `words`.
fn said(words: &Localizer, key: &str, args: &[Arg<'_>]) -> String {
    words.text(key, args)
}

/// What the elements of `root` say: their labels, values, descriptions and placeholders.
fn texts(root: &impl ElementRoot) -> Vec<String> {
    ElementQuery::from_root(root)
        .match_descendants()
        .find_all()
        .iter()
        .flat_map(|element| {
            [
                element.accessible_label(),
                element.accessible_value(),
                element.accessible_description(),
                element.accessible_placeholder_text(),
            ]
        })
        .flatten()
        .map(|text| text.to_string())
        .filter(|text| !text.is_empty())
        .collect()
}

/// Whether `c` is Hangul: a syllable or a jamo.
fn is_hangul(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11FF}'
        | '\u{3130}'..='\u{318F}'
        | '\u{A960}'..='\u{A97F}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{D7B0}'..='\u{D7FF}')
}

/// No text of `root` holds Hangul, but the name of the Korean language, which every language
/// writes in Korean (보기 ▸ 테마's "Language: 한국어").
fn no_korean(root: &impl ElementRoot, of: &str) {
    let korean = Localizer::new(Lang::Ko).text("view-language-ko", &[]);
    let name = korean.rsplit(' ').next().unwrap_or_default().to_owned();
    let found: Vec<String> = texts(root)
        .into_iter()
        .filter(|text| text.replace(&name, "").chars().any(is_hangul))
        .collect();
    assert!(found.is_empty(), "{of}: Korean in English: {found:#?}");
}

/// No text of `root` is a word of the windows that only English has (one Korean says
/// otherwise) and that `root` did not show in Korean before (`before`: the name of a key, such
/// as Delete, is the same in both): no English is left among the Korean words.
fn no_english(root: &impl ElementRoot, before: &[String], of: &str) {
    let (english, korean) = (Localizer::new(Lang::En), Localizer::new(Lang::Ko));
    let only_english: HashSet<String> = tr_keys()
        .map(|key| (english.text(key, &[]), korean.text(key, &[])))
        .filter(|(english, korean)| english != korean)
        .map(|(english, _)| english)
        .collect();
    let found: Vec<String> = texts(root)
        .into_iter()
        .filter(|text| only_english.contains(text) && !before.contains(text))
        .collect();
    assert!(found.is_empty(), "{of}: English in Korean: {found:#?}");
}

/// How many elements of `root` are labelled `label` with `role`.
fn labelled(root: &impl ElementRoot, label: &str, role: AccessibleRole) -> usize {
    ElementHandle::find_by_accessible_label(root, label)
        .filter(|element| element.accessible_role() == Some(role))
        .count()
}

/// How many texts of `root` read `text`.
fn shown(root: &impl ElementRoot, text: &str) -> usize {
    labelled(root, text, AccessibleRole::Text)
}

/// The left pane's status line, as Rust gave it.
fn status(window: &MainWindow) -> String {
    window.get_left_pane().status.to_string()
}

/// The words of the `›` after the left pane's own folder in its path row.
fn subfolders(window: &MainWindow) -> SharedString {
    let crumbs = window.get_left_pane().crumbs;
    crumbs
        .row_data(crumbs.row_count() - 1)
        .expect("the last piece")
        .subfolders
}

/// The rows, the path row and the status line say what they show in `words`.
fn the_rust_words_are_in(window: &MainWindow, words: &Localizer) {
    let select = said(words, "row-select", &[("name", "x.txt".into())]);
    assert_eq!(
        labelled(window, &select, AccessibleRole::Checkbox),
        1,
        "{select}"
    );
    let folders = said(words, "crumb-subfolders", &[("name", "left".into())]);
    assert_eq!(subfolders(window).as_str(), folders);
    assert!(
        labelled(window, &folders, AccessibleRole::Button) > 0,
        "{folders}"
    );
    let items = said(words, "status-items", &[("count", i18n::count(1))]);
    assert!(status(window).contains(&items), "{}", status(window));
}

/// Types `text` into the field with the keys.
fn type_in(window: &MainWindow, text: &str) {
    for c in text.chars() {
        let key: SharedString = c.to_string().into();
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key });
    }
}

/// Shift+← in the field.
fn shift_left(window: &MainWindow) {
    let keys: [SharedString; 2] = [Key::Shift.into(), Key::LeftArrow.into()];
    for key in &keys {
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
    }
    for key in keys.iter().rev() {
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.clone() });
    }
}

/// 보기 ▸ 테마 changes the language at once, in every window: the main window and the job
/// panel's own window take every word of theirs (`Tr`) in the new language, and so do the
/// texts Rust made for them: the name of a row's checkbox, the words of the path row's `›`,
/// the status line, a running job's line, the sidebar's places. No Korean is left in English,
/// nor English in Korean once it is chosen back. The tray icon is asked to take its words again
/// (`notify`'s own test sees its component do it) and is given a tooltip in the new language;
/// one made now has every word in it, and so does a notice window (which shows only before or
/// instead of the main window). The settings keep the choice.
#[test]
fn switching_the_language_rewords_every_window() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    let window = &bench.window;
    window.invoke_command("toggle-checkboxes".into());
    bench.copy_runs("x.txt");
    window.invoke_command("toggle-jobs-window".into());
    slint::platform::update_timers_and_animations();
    let own = bench.job_window().expect("the job panel's own window");
    assert!(own.window().is_visible());
    bench.open_photos(&["1.png"]);
    bench.photo_is_read(0, 30, 20);
    let photos = bench.photo_window().expect("the photo viewer");
    photos.invoke_act(PhotoAct::Facts);
    all_said(window, &korean, "main window");
    all_said(&own, &korean, "job window");
    all_said(&photos, &korean, "photo viewer");
    the_rust_words_are_in(window, &korean);
    let (main_before, own_before) = (texts(window), texts(&own));
    let camera = |words: &Localizer| said(words, "photo-fact-camera", &[]) + ": X-T5";
    assert_eq!(shown(&photos, &camera(&korean)), 1);
    let copying = said(&korean, "job-doing", &[("work", "copy".into())]);
    assert!(shown(&own, &copying) > 0, "{copying} in the job window");
    let trash = said(&korean, "place-trash", &[]);
    assert!(texts(window).contains(&trash), "{trash} in the sidebar");
    // A notice that shows, in Korean.
    window.invoke_show_notice("알림".into());
    assert!(shown(window, "알림") > 0);

    // The viewer takes the new words while it is open.
    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    all_said(&photos, &english, "photo viewer in English");
    assert_eq!(shown(&photos, &camera(&english)), 1);
    no_korean(&photos, "photo viewer");
    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    all_said(&photos, &korean, "photo viewer in Korean again");

    // The jobs go on behind the tray icon, in Korean.
    bench.to_tray();
    let tray = bench.tray().expect("the tray icon");
    assert!(tray.status.contains(&copying), "{}", tray.status);
    let rewords = bench.tray_rewords();

    // English, from 보기 ▸ 테마 (with more windows, another window could choose it meanwhile).
    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(bench.settings().language, LanguageChoice::En);
    assert_eq!(window.get_language_choice(), ENGLISH);
    assert_eq!(bench.tray_rewords(), rewords + 1);
    let tray = bench.tray().expect("the tray icon");
    let copying = said(&english, "job-doing", &[("work", "copy".into())]);
    assert!(tray.status.contains(&copying), "{}", tray.status);
    assert!(!tray.status.chars().any(is_hangul), "{}", tray.status);
    // A tray icon made now speaks English; it goes before Slint runs its change handlers,
    // which would make the system's icon (on macOS only the main thread may).
    let made = ui_bridge::new_job_tray().expect("a tray icon");
    all_said(&made, &english, "a tray icon made now");
    drop(made);
    bench.from_tray();
    let own = bench.job_window().expect("the job panel's own window");
    assert!(window.window().is_visible() && own.window().is_visible());
    all_said(window, &english, "main window in English");
    all_said(&own, &english, "job window in English");
    the_rust_words_are_in(window, &english);
    assert!(shown(&own, &copying) > 0, "{copying} in the job window");
    let trash = said(&english, "place-trash", &[]);
    assert!(texts(window).contains(&trash), "{trash} in the sidebar");
    assert_eq!(shown(window, "알림"), 0, "the Korean notice went");
    no_korean(window, "main window");
    no_korean(&own, "job window");
    let notice = ui_bridge::new_notice_window().expect("a notice window");
    all_said(&notice, &english, "a notice window made now");

    // Korean again: the first words, and no English left.
    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::Ko);
    assert_eq!(bench.settings().language, LanguageChoice::Ko);
    all_said(window, &korean, "main window in Korean again");
    all_said(&own, &korean, "job window in Korean again");
    the_rust_words_are_in(window, &korean);
    no_english(window, &main_before, "main window");
    no_english(&own, &own_before, "job window");
    bench.finish();
}

/// A dialog that shows as the language changes says its title and its buttons in the new
/// language, and its field keeps the name typed and the part of it selected.
#[test]
fn switching_the_language_rewords_an_open_dialog() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    window.invoke_row_clicked(0, 0, false, false, false);
    window.invoke_row_released(0, 0);
    window.invoke_command("rename".into());
    slint::platform::update_timers_and_animations();
    let title = said(&korean, "name-rename-title", &[]);
    let field = |title: &str| {
        ElementHandle::find_by_accessible_label(window, title)
            .find(|element| element.accessible_role() == Some(AccessibleRole::TextInput))
            .unwrap_or_else(|| panic!("the field of {title}"))
    };
    assert_eq!(field(&title).accessible_value().as_deref(), Some("x.txt"));
    // A new name for the part selected (the name before its extension), then its last letter
    // selected.
    type_in(window, "abc");
    shift_left(window);
    assert_eq!(field(&title).accessible_value().as_deref(), Some("abc.txt"));
    let buttons = |words: &Localizer| {
        ["common-cancel", "common-ok"]
            .map(|key| labelled(window, &said(words, key, &[]), AccessibleRole::Button))
    };
    assert!(buttons(&korean).iter().all(|&count| count > 0));
    let before = texts(window);

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    let title = said(&english, "name-rename-title", &[]);
    assert!(shown(window, &title) > 0, "the title {title}");
    assert_eq!(shown(window, &said(&korean, "name-rename-title", &[])), 0);
    assert!(buttons(&english).iter().all(|&count| count > 0));
    assert_eq!(buttons(&korean), [0, 0]);
    assert_eq!(field(&title).accessible_value().as_deref(), Some("abc.txt"));
    no_korean(window, "the window with the dialog");
    // The selection stayed: what is typed replaces it.
    type_in(window, "q");
    assert_eq!(field(&title).accessible_value().as_deref(), Some("abq.txt"));

    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    let title = said(&korean, "name-rename-title", &[]);
    assert!(shown(window, &title) > 0, "the title {title}");
    assert_eq!(field(&title).accessible_value().as_deref(), Some("abq.txt"));
    assert!(buttons(&korean).iter().all(|&count| count > 0));
    no_english(window, &before, "the window with the dialog");
    bench.finish();
}

/// The settings of AI in the other language while they show: every text of them, what was said of a key as
/// well, and what is typed into the field stays there.
#[test]
fn the_settings_of_ai_take_the_new_words() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    window.invoke_command("ai-settings".into());
    window.invoke_ai_chosen("switch".into(), 0);
    window.invoke_ai_chosen("add".into(), 0);
    let press = |key: Key, times: usize| {
        for _ in 0..times {
            type_in(window, &char::from(key).to_string());
        }
        slint::platform::update_timers_and_animations();
    };
    press(Key::Tab, 5);
    // No key has a letter of Korean.
    window.invoke_ai_key_given("키".into());
    type_in(window, "abc");
    slint::platform::update_timers_and_animations();
    // The keys are in the field of the key, and there again in the end. What is scrolled out of sight is not
    // found: the switch shows the top, and the button behind it the end.
    let walk = |words: &Localizer, other: &Localizer| {
        let field = ElementHandle::find_by_accessible_label(window, &said(words, "ai-key", &[]))
            .find(|element| element.accessible_role() == Some(AccessibleRole::TextInput));
        let typed = field.and_then(|field| field.accessible_value());
        assert!(typed.is_some_and(|dots| !dots.is_empty()));
        for (back, says) in [
            (0, ["ai-key-odd", "ai-limit-tip"]),
            (5, ["ai-intro-send", "ai-what-is-key"]),
            (1, ["ai-never", "ai-network"]),
        ] {
            press(Key::Backtab, back);
            for key in says {
                assert_eq!(shown(window, &said(words, key, &[])), 1, "{key}");
                assert_eq!(shown(window, &said(other, key, &[])), 0, "{key}");
            }
            if matches!(words.lang(), Lang::En) {
                no_korean(window, "the settings of AI");
            }
        }
        press(Key::Tab, 6);
    };
    walk(&korean, &english);
    let before = texts(window);

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    walk(&english, &korean);

    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    no_english(window, &before, "the settings of AI");
    walk(&korean, &english);
    bench.finish();
}

/// The labels of the items of the menu the app draws (THEME-07) that show, panel by panel.
fn menu_items(window: &MainWindow) -> Vec<String> {
    ElementHandle::find_by_element_type_name(window, "MenuFrame")
        .filter(|panel| panel.size().height > 0.0)
        .flat_map(|panel| {
            panel
                .query_descendants()
                .match_accessible_role(AccessibleRole::ListItem)
                .find_all()
        })
        .filter_map(|item| item.accessible_label())
        .map(|label| label.to_string())
        .collect()
}

/// Clicks item `label` of the menu the app draws.
fn choose(window: &MainWindow, label: &str) {
    ElementHandle::find_by_accessible_label(window, label)
        .find(|element| element.accessible_role() == Some(AccessibleRole::ListItem))
        .unwrap_or_else(|| panic!("the menu shows {label}"))
        .mock_single_click(slint::platform::PointerEventButton::Left);
}

/// The panels of the menu the app draws that show, each its name for the screen readers and the
/// names of its items, the menu's own first.
fn menu_panels(window: &MainWindow) -> Vec<(String, Vec<String>)> {
    ElementHandle::find_by_element_type_name(window, "MenuFrame")
        .filter(|panel| panel.size().height > 0.0)
        .map(|panel| {
            let items = panel
                .query_descendants()
                .match_accessible_role(AccessibleRole::ListItem)
                .find_all()
                .into_iter()
                .filter_map(|item| item.accessible_label())
                .map(|label| label.to_string())
                .collect();
            let title = panel.accessible_label().unwrap_or_default().to_string();
            (title, items)
        })
        .collect()
}

/// Clicks item `label` of the deepest panel of the menu the app draws that shows (a panel above
/// may have an item of the same name).
fn choose_deepest(window: &MainWindow, label: &str) {
    ElementHandle::find_by_element_type_name(window, "MenuFrame")
        .filter(|panel| panel.size().height > 0.0)
        .last()
        .expect("a panel of the menu shows")
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .find(|item| item.accessible_label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("the deepest panel shows {label}"))
        .mock_single_click(slint::platform::PointerEventButton::Left);
}

/// The 보기 menu, which the app draws (THEME-07), speaks the language chosen at once: one that
/// shows as the language changes (another window chose it) says its items in the new words where
/// it is, its sub-menu still open, and so does one opened again. A choice from its own 테마
/// sub-menu closes it, and opened again it speaks the language chosen there. The names of 열 ▸
/// 열 순서 are the columns' own, which the pane has in the new words only once the state has
/// said them again: open as the language changes, they come in the new words, and so does the
/// name of the panel opened from one.
#[test]
fn switching_the_language_rewords_the_view_menu() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    let open = |words: &Localizer| {
        let view = said(words, "toolbar-view", &[]);
        ElementHandle::find_by_accessible_label(window, &view)
            .find(|element| element.accessible_role() == Some(AccessibleRole::Button))
            .unwrap_or_else(|| panic!("the {view} button"))
            .invoke_accessible_default_action();
    };
    let has = |words: &Localizer, keys: &[&str]| {
        let items = menu_items(window);
        for key in keys {
            let word = said(words, key, &[]);
            assert!(items.contains(&word), "{word} among {items:#?}");
        }
    };
    let theme = [
        "view-theme",
        "view-show-hidden",
        "view-theme-light",
        "view-language-en",
    ];
    open(&korean);
    choose(window, &said(&korean, "view-theme", &[]));
    has(&korean, &theme);
    let (count, before) = (menu_items(window).len(), texts(window));

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(
        menu_items(window).len(),
        count,
        "the same items, the sub-menu open"
    );
    has(&english, &theme);
    no_korean(window, "the window with the 보기 menu");
    // Opened again, the same.
    for _ in 0..2 {
        press(window, Key::Escape);
    }
    assert_eq!(menu_items(window), Vec::<String>::new());
    open(&english);
    choose(window, &said(&english, "view-theme", &[]));
    assert_eq!(menu_items(window).len(), count);
    has(&english, &theme);
    no_korean(window, "the window with the 보기 menu opened again");

    // Korean, from the menu itself.
    choose(window, &said(&english, "view-language-ko", &[]));
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::Ko);
    assert_eq!(
        menu_items(window),
        Vec::<String>::new(),
        "the choice closed the menu"
    );
    open(&korean);
    choose(window, &said(&korean, "view-theme", &[]));
    has(&korean, &theme);
    no_english(window, &before, "the window with the 보기 menu");
    for _ in 0..2 {
        press(window, Key::Escape);
    }

    // 열 ▸ 열 순서 ▸ 크기 open as the language changes, and changes back.
    let column_order = |words: &Localizer| {
        let panels = menu_panels(window);
        let [.., (order, names), (size, _)] = panels.as_slice() else {
            panic!("열 ▸ 열 순서 ▸ 크기 open: {panels:#?}");
        };
        assert_eq!(order, &said(words, "view-column-order", &[]), "{panels:#?}");
        assert_eq!(size, &said(words, "column-size", &[]), "{panels:#?}");
        for key in ["column-size", "column-modified"] {
            let word = said(words, key, &[]);
            assert!(names.contains(&word), "{word} among {names:#?}");
        }
    };
    open(&korean);
    for key in ["view-columns", "view-column-order", "column-size"] {
        choose_deepest(window, &said(&korean, key, &[]));
    }
    column_order(&korean);
    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    column_order(&english);
    no_korean(window, "the window with 열 ▸ 열 순서 open");
    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::Ko);
    column_order(&korean);
    for _ in 0..4 {
        press(window, Key::Escape);
    }
    assert_eq!(menu_items(window), Vec::<String>::new());
    bench.finish();
}

/// The item menu, which the app draws since THEME-07, speaks the language chosen where it shows
/// (another window chose it): its name, its commands with their keys, the same items for the
/// same row; and so does one opened again.
#[test]
fn switching_the_language_rewords_an_open_item_menu() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    let open = || {
        ElementHandle::find_by_accessible_label(window, "x.txt")
            .find(|element| element.accessible_role() == Some(AccessibleRole::ListItem))
            .expect("the row of x.txt")
            .mock_single_click(slint::platform::PointerEventButton::Right);
    };
    let commands = [
        "command-move-to",
        "command-copy-to",
        "command-rename",
        "command-properties",
    ];
    let has = |words: &Localizer| {
        let panels = menu_panels(window);
        let [(name, items)] = panels.as_slice() else {
            panic!("the item menu alone: {panels:#?}");
        };
        assert_eq!(name, &said(words, "item-menu-name", &[]));
        for key in commands {
            let word = said(words, key, &[]);
            assert!(items.contains(&word), "{word} among {items:#?}");
        }
        items.len()
    };
    open();
    let count = has(&korean);

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(has(&english), count, "the same items, still open");
    no_korean(window, "the window with the item menu");
    press(window, Key::Escape);
    assert_eq!(menu_items(window), Vec::<String>::new());
    open();
    assert_eq!(has(&english), count, "opened again");
    press(window, Key::Escape);
    bench.finish();
}

/// The visit history's menu, which the app draws since THEME-07, speaks the language chosen
/// where it shows: its name, and the line of 내 PC, which is a word of the app's, checked as the
/// folder shown; a folder's own name stays as it is.
#[test]
fn switching_the_language_rewords_an_open_visits_menu() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    window.invoke_path_entered(0, "shell://computer".into());
    bench.list_computer();
    slint::platform::update_timers_and_animations();
    // Both ways, from its key.
    window.invoke_show_visits_menu(-1);
    let lines = |words: &Localizer| {
        let panels = menu_panels(window);
        let [(name, items)] = panels.as_slice() else {
            panic!("the visits menu alone: {panels:#?}");
        };
        assert_eq!(name, &said(words, "toolbar-visits", &[]));
        items.clone()
    };
    let before = lines(&korean);
    let computer = |words: &Localizer| said(words, "place-computer", &[]);
    assert!(before.contains(&computer(&korean)), "{before:#?}");
    assert!(
        before.iter().any(|line| line.starts_with("left — ")),
        "{before:#?}"
    );

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    let after = lines(&english);
    assert_eq!(after.len(), before.len(), "the same lines, still open");
    assert!(after.contains(&computer(&english)), "{after:#?}");
    assert!(
        after.iter().any(|line| line.starts_with("left — ")),
        "{after:#?}"
    );
    no_korean(window, "the window with the visits menu");
    press(window, Key::Escape);
    assert_eq!(menu_items(window), Vec::<String>::new());
    bench.finish();
}

/// The menus of a tab and of a favorite, which the app draws since THEME-07 as the menus of a
/// list are, speak the language chosen where they show, their names for the screen readers too,
/// each still open with the same items; a tab's title and a favorite's name are the folders' own.
#[test]
fn switching_the_language_rewords_an_open_tab_menu_and_favorite_menu() {
    let _turn = turn();
    let (bench, dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    let kept = Place {
        label: "keepsake".to_owned(),
        path: VPath::local(dir.path().join("left")).expect("a local path"),
        kind: PlaceKind::Kept,
        space: None,
        ejects: None,
    };
    bench.set_places(&[kept, system_drive()]);
    slint::platform::update_timers_and_animations();
    let menus: [(&str, AccessibleRole, &str, &[&str]); 2] = [
        (
            "left",
            AccessibleRole::Tab,
            "tab-menu-name",
            &["common-close", "tab-duplicate", "tab-pin", "tab-reopen"],
        ),
        (
            "keepsake",
            AccessibleRole::ListItem,
            "favorite-menu-name",
            &[
                "command-open",
                "sidebar-open-other",
                "sidebar-remove-favorite",
                "sidebar-move-down",
            ],
        ),
    ];
    for (label, role, name, keys) in menus {
        let open = || {
            ElementHandle::find_by_accessible_label(window, label)
                .find(|element| element.accessible_role() == Some(role))
                .unwrap_or_else(|| panic!("{label} shows"))
                .mock_single_click(slint::platform::PointerEventButton::Right);
        };
        let has = |words: &Localizer| {
            let panels = menu_panels(window);
            let [(title, items)] = panels.as_slice() else {
                panic!("the menu of {label} alone: {panels:#?}");
            };
            assert_eq!(title, &said(words, name, &[]), "{label}");
            for key in keys {
                let word = said(words, key, &[]);
                assert!(items.contains(&word), "{word} among {items:#?}");
            }
            items.len()
        };
        open();
        let count = has(&korean);
        window.invoke_language_chosen(ENGLISH);
        slint::platform::update_timers_and_animations();
        assert_eq!(i18n::lang(), Lang::En);
        assert_eq!(has(&english), count, "{label}: the same items, still open");
        no_korean(window, &format!("the window with the menu of {label}"));
        press(window, Key::Escape);
        assert_eq!(menu_items(window), Vec::<String>::new());
        window.invoke_language_chosen(KOREAN);
        slint::platform::update_timers_and_animations();
        assert_eq!(i18n::lang(), Lang::Ko);
    }
    bench.finish();
}

/// Presses and releases `key`.
fn press(window: &MainWindow, key: Key) {
    let text: SharedString = key.into();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
}

/// The system's drive as a worker finds it for the sidebar, named as the app names it in the
/// language of the moment: `/`, or `C:\` on Windows. Nothing looks at it.
fn system_drive() -> Place {
    let (path, kind) = if cfg!(windows) {
        (r"C:\", RootKind::Letter('C'))
    } else {
        ("/", RootKind::System)
    };
    Place {
        label: places::drive_label(&kind),
        path: VPath::local(path).expect("a local root"),
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    }
}

/// The name of the system's drive in `words`.
fn disk_name(words: &Localizer) -> String {
    if cfg!(windows) {
        said(words, "place-local-disk", &[("letter", "C".into())])
    } else {
        said(words, "place-system-disk", &[])
    }
}

/// The names of the rows of pane `side` (0 the left one), as Rust gave them.
fn row_names(window: &MainWindow, side: usize) -> Vec<String> {
    let pane = if side == 0 {
        window.get_left_pane()
    } else {
        window.get_right_pane()
    };
    pane.rows.iter().map(|row| row.name.to_string()).collect()
}

/// How many items of the window's lists (the panes' and the sidebar's) are the system's drive
/// named in `words`, and how many checkboxes are named for it.
fn drive_rows(window: &MainWindow, words: &Localizer) -> (usize, usize) {
    let name = disk_name(words);
    let select = said(words, "row-select", &[("name", name.as_str().into())]);
    (
        labelled(window, &name, AccessibleRole::ListItem),
        labelled(window, &select, AccessibleRole::Checkbox),
    )
}

/// 내 PC names its drives as the sidebar does, in the language of the moment: a pane that shows
/// it, and a tab on it behind another one, take their rows' names again at a switch (a row keeps
/// the name of its place, `Entry::label`), and their checkboxes' names with them. No Korean is
/// left in English (in the rows, the checkboxes, the tabs' titles), nor English once Korean is
/// chosen back.
#[test]
fn switching_the_language_renames_the_drives_of_this_pc() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    let [computer, trash] = places::shell_places();
    bench.set_places(&[computer, system_drive(), trash]);
    window.invoke_command("toggle-checkboxes".into());
    // 내 PC in the right pane, and in a second tab of the left one, behind its first.
    window.invoke_path_entered(1, "shell://computer".into());
    window.invoke_tab_added(0);
    window.invoke_path_entered(0, "shell://computer".into());
    bench.list_computer();
    window.invoke_tab_selected(0, 0);
    slint::platform::update_timers_and_animations();
    assert_eq!(row_names(window, 1), [disk_name(&korean)]);
    assert_eq!(row_names(window, 0), ["x.txt"]);
    let rows_before = drive_rows(window, &korean);
    assert_eq!(rows_before.1, 1, "the checkbox of the right pane's row");
    assert_eq!(drive_rows(window, &english), (0, 0));
    let before = texts(window);

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(row_names(window, 1), [disk_name(&english)]);
    assert_eq!(drive_rows(window, &english), rows_before);
    assert_eq!(drive_rows(window, &korean), (0, 0));
    no_korean(window, "the window with 내 PC");
    // The tab behind took its words too.
    window.invoke_tab_selected(0, 1);
    slint::platform::update_timers_and_animations();
    assert_eq!(row_names(window, 0), [disk_name(&english)]);
    assert_eq!(drive_rows(window, &korean), (0, 0));
    no_korean(window, "the window with two tabs on 내 PC");

    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    assert_eq!(row_names(window, 0), [disk_name(&korean)]);
    assert_eq!(row_names(window, 1), [disk_name(&korean)]);
    assert_eq!(drive_rows(window, &english), (0, 0));
    no_english(window, &before, "the window with two tabs on 내 PC");
    bench.finish();
}

/// The places a worker found before a switch, which come after it, take their names in the
/// new language as they come: the sidebar's, and the rows of 내 PC.
#[test]
fn places_found_before_a_switch_come_in_its_language() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let english = Localizer::new(Lang::En);
    window.invoke_path_entered(1, "shell://computer".into());
    bench.list_computer();
    let found = {
        let [computer, trash] = places::shell_places();
        [computer, system_drive(), trash]
    };

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    bench.set_places(&found);
    bench.list_computer();
    let computer = said(&english, "place-computer", &[]);
    assert!(
        texts(window).contains(&computer),
        "{computer} in the sidebar"
    );
    assert!(
        texts(window).contains(&disk_name(&english)),
        "the drive in the sidebar"
    );
    assert_eq!(
        row_names(window, 1),
        [disk_name(&english)],
        "the drive in 내 PC"
    );
    no_korean(window, "the window");
    bench.finish();
}

/// A note of work still running (a worker checks the originals of copies an undo could not
/// send to the trash) does not go at a switch, as a notice of what happened does: it says
/// itself again in the new language, and again in the first one once that is chosen back.
#[test]
fn a_note_of_work_still_running_stays_in_the_new_language() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    bench.copies_check_runs("x.txt");
    let checking = |words: &Localizer| shown(window, &said(words, "copies-checking", &[]));
    assert!(checking(&korean) > 0, "the note shows");

    window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert!(checking(&english) > 0, "the note shows in English");
    assert_eq!(checking(&korean), 0);

    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    assert!(checking(&korean) > 0, "the note shows in Korean");
    assert_eq!(checking(&english), 0);
    bench.finish();
}

/// A dialog open in one window says its words in the language another window chose (LAY-07),
/// and its keys stay on the button they were on: the language alone gives no dialog a new start.
#[test]
fn a_dialog_in_one_window_takes_the_language_another_chose_and_keeps_its_button() {
    let _turn = turn();
    let (bench, _dir) = bench();
    let beside = bench.beside();
    let window = &bench.window;
    let (korean, english) = (Localizer::new(Lang::Ko), Localizer::new(Lang::En));
    // The bench's window asks before the app ends, while its copy runs; Tab puts the keys on
    // 취소 (Enter alone would quit).
    bench.copy_runs("x.txt");
    bench.ask_to_quit();
    assert!(bench.asks());
    let title = |words: &Localizer| shown(window, &said(words, "quit-title", &[]));
    assert!(title(&korean) > 0, "the question shows");
    press(window, Key::Tab);

    // English, from the other window's 보기 ▸ 테마.
    beside.window.invoke_language_chosen(ENGLISH);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(window.get_language_choice(), ENGLISH);
    assert!(title(&english) > 0, "the question in English");
    assert_eq!(title(&korean), 0);
    let cancel = said(&english, "common-cancel", &[]);
    assert!(labelled(window, &cancel, AccessibleRole::Button) > 0);
    no_korean(window, "the window with the question");
    no_korean(&beside.window, "the window that chose");
    // The keys are still on 취소: Enter cancels, and the app goes on.
    press(window, Key::Return);
    slint::platform::update_timers_and_animations();
    assert!(!bench.asks(), "the question was answered");
    assert!(!bench.quitting());
    assert!(window.window().is_visible());

    window.invoke_language_chosen(KOREAN);
    slint::platform::update_timers_and_animations();
    assert_eq!(i18n::lang(), Lang::Ko);
    assert_eq!(beside.window.get_language_choice(), KOREAN);
    drop(beside);
    bench.finish();
}
