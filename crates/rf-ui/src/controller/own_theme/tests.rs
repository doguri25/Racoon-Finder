//! 내 테마 and 시스템 강조색 쓰기 from the menu to what the windows show.

use rf_core::{Entry, EntryKind};

use super::super::testkit::Bench;
use super::*;
use crate::state::LEFT;
use crate::theme::Builtin;

fn bench(dir: &Path, names: &[&str]) -> Bench {
    i_slint_backend_testing::init_no_event_loop();
    let (left, right) = (dir.join("left"), dir.join("right"));
    let entries: Vec<Entry> = names
        .iter()
        .map(|name| Entry::new(*name, EntryKind::File))
        .collect();
    let bench = Bench::new(dir, &left, &right, &entries, (1000.0, 700.0));
    crate::ui_bridge::follow_theme(&bench.window);
    bench
}

fn shown(bench: &Bench) -> Tokens {
    slint::platform::update_timers_and_animations();
    crate::ui_bridge::shown_theme(&bench.window)
}

/// What the window keeps of a theme: all but its light.
fn plain(theme: Builtin) -> Tokens {
    Tokens {
        light: None,
        ..theme.tokens()
    }
}

#[test]
fn the_menu_offers_a_theme_file_only_when_one_is_chosen() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path(), &["a.toml", "b.txt"]);
    let c = bench.controller();
    let facts = || c.own_theme_facts();
    assert!(!facts().is_there && facts().can_save);
    let choose = |row| {
        c.update(|state| state.click_row(LEFT, row, false, false));
    };
    choose(0);
    assert!(facts().can_use);
    choose(1);
    assert!(!facts().can_use);
    bench.finish();
}

#[test]
fn a_theme_that_is_taken_shows_at_once_and_a_refused_one_changes_nothing() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path(), &["a.toml"]);
    let c = bench.controller();
    c.choose_theme(ThemeChoice::Dark);
    assert_eq!(shown(&bench), plain(Builtin::Dark));

    c.theme_file_taken("a.toml", Err(Refused::TooLarge));
    assert_eq!(c.look.get().theme, ThemeChoice::Dark);
    assert_eq!(shown(&bench), plain(Builtin::Dark));

    c.theme_file_taken("a.toml", Ok(Builtin::Moon.tokens()));
    assert_eq!(c.look.get().theme, ThemeChoice::Own);
    assert_eq!(shown(&bench), plain(Builtin::Moon));
    assert!(c.own_theme_facts().is_there);
    // The same choice again, another file.
    c.theme_file_taken("b.toml", Ok(Builtin::Dusk.tokens()));
    assert_eq!(shown(&bench), plain(Builtin::Dusk));
    bench.finish();
}

#[test]
fn the_accent_of_the_system_comes_and_goes_with_its_item() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(dir.path(), &["a.toml"]);
    let c = bench.controller();
    c.choose_theme(ThemeChoice::Light);
    assert!(c.own_theme_facts().takes_accent && !c.own_theme_facts().follows_accent);
    c.accent_chosen();
    assert!(c.own_theme_facts().follows_accent);
    Controller::accent_is(Some([0, 95, 184]));
    assert_ne!(
        shown(&bench).color.accent,
        Builtin::Light.tokens().color.accent
    );
    c.accent_chosen();
    assert_eq!(shown(&bench), plain(Builtin::Light));
    c.choose_theme(ThemeChoice::Aurora);
    assert!(!c.own_theme_facts().takes_accent);
    bench.finish();
}

#[test]
fn the_start_tells_only_of_a_chosen_theme_that_is_gone() {
    let dir = tempfile::tempdir().expect("a temp dir");
    assert!(!at_start(dir.path(), ThemeChoice::Glow));
    assert!(at_start(dir.path(), ThemeChoice::Own));
    std::fs::write(own_theme::FILE.path(dir.path()), Builtin::Dawn.file()).expect("written");
    assert!(!at_start(dir.path(), ThemeChoice::Own));
    assert!(own_theme::is_there());
}
