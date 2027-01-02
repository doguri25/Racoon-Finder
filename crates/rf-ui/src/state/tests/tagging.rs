//! How labels and tags are given and taken off: by the keys, by 라벨과 태그 ▸ of the item menu, and in the two
//! windows; what is not touched, what can have none, and one undo for all of it.

use std::ffi::OsStr;

use rf_core::Missing;
use rf_jobs::{JobSpec, UndoRecord};
use rf_vfs::ShellPlace;

use super::archive::in_archive;
use super::collections::{at, notices, row, showing};
use super::jobs::finish;
use super::trash::in_trash;
use super::*;
use crate::collections::Kept;
use crate::dialogs::Modal;
use crate::state::Gave;
use crate::stickers::past::Said;
use crate::stickers::tests::{add, give, items, label_at, tag};
use crate::stickers::{
    Change, Changed, LONGEST_LABEL_NAME, LONGEST_TAG, Label, MOST_TAGS, Stickers, Tag, Targets,
};
use crate::words::{self, Blocked};

/// The window over the folders `a`, with the files `names` in it, and `b`.
fn window(names: &[&str]) -> AppState {
    ready(names.iter().map(|name| file(name)).collect(), vec![])
}

/// The items `names` of `a` get what `change` gives, elsewhere.
fn wear(state: &mut AppState, names: &[&str], change: &Change) {
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).change(&items("a", names), change);
    hear(state, all);
}

/// The window hears of `all`, as it does of each change.
fn hear(state: &mut AppState, all: Arc<Stickers>) {
    state.set_stickers(all);
    state.settle_views(&mut Vec::new());
}

/// Chooses the first `count` rows of the left pane.
fn choose(state: &mut AppState, count: usize) {
    for row in 0..count {
        state.click_row(LEFT, row, row > 0, false);
    }
}

/// Does to the labels and tags what the one of `effects` asks for, as the window does.
fn done(state: &mut AppState, effects: &[Effect]) -> Changed {
    let [Effect::Stickers(StickerWork::Give(asked))] = effects else {
        panic!("nothing to give: {effects:?}");
    };
    let mut all = Arc::clone(state.stickers());
    let changed = asked.do_to(Arc::make_mut(&mut all)).changed;
    hear(state, all);
    changed
}

fn ctrl(state: &mut AppState, key: &str) -> Vec<Effect> {
    press(state, key, CTRL).expect("a command of the window")
}

/// What an undo leaves.
fn undo(state: &mut AppState) {
    let order = state.history.order;
    let effects = ctrl(state, "z");
    assert!(
        matches!(effects[..], [Effect::TurnStickers { again: false, .. }]),
        "{effects:?}"
    );
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).turn(false, order).expect("a step");
    hear(state, all);
}

fn labels(state: &AppState, names: &[&str]) -> Vec<Option<Label>> {
    let of = |name: &&str| label_at(state.stickers(), &format!("a/{name}"));
    names.iter().map(of).collect()
}

/// The tags of the item `name` of `a`.
fn tags(state: &AppState, name: &str) -> Vec<String> {
    let sticker = state.stickers().at(&at(&format!("a/{name}")));
    let tags = sticker.map(|sticker| &sticker.tags).into_iter().flatten();
    tags.map(|tag| tag.text().to_owned()).collect()
}

fn form(state: &AppState) -> &TagForm {
    match state.modal() {
        Some(Modal::Tags(form)) => form,
        other => panic!("another window: {other:?}"),
    }
}

fn names(state: &AppState) -> &LabelNames {
    match state.modal() {
        Some(Modal::LabelNames(names)) => names,
        other => panic!("another window: {other:?}"),
    }
}

fn chips(state: &AppState) -> Vec<(&str, Spread)> {
    let chips = form(state).chips.iter();
    chips.map(|(tag, spread)| (tag.text(), *spread)).collect()
}

fn offers(state: &AppState) -> Vec<&str> {
    form(state).offers.iter().map(Tag::text).collect()
}

/// Opens 태그 달기 with its key.
fn open_tags(state: &mut AppState) {
    assert_eq!(ctrl(state, "8"), []);
}

fn key(state: &mut AppState, key: TagKey) {
    assert_eq!(state.tag_key(key), []);
}

#[test]
fn a_label_all_have_comes_off() {
    let mut state = window(&["x", "y", "z"]);
    wear(&mut state, &["x", "y"], &give(Label::Red));
    choose(&mut state, 2);
    let effects = ctrl(&mut state, "1");
    assert_eq!(done(&mut state, &effects).items, 2);
    assert_eq!(labels(&state, &["x", "y"]), [None, None]);
    // And it comes again with the same key.
    let effects = ctrl(&mut state, "1");
    assert_eq!(done(&mut state, &effects).items, 2);
    assert_eq!(labels(&state, &["x", "y"]), [Some(Label::Red); 2]);
    // Another key gives another label: an item has one at most.
    let effects = ctrl(&mut state, "5");
    done(&mut state, &effects);
    assert_eq!(
        labels(&state, &["x", "y", "z"]),
        [Some(Label::Blue), Some(Label::Blue), None]
    );
}

#[test]
fn a_label_some_have_goes_to_all() {
    let mut state = window(&["x", "y", "z"]);
    wear(&mut state, &["x"], &give(Label::Green));
    wear(&mut state, &["y"], &give(Label::Gray));
    choose(&mut state, 3);
    let effects = ctrl(&mut state, "4");
    assert_eq!(done(&mut state, &effects).items, 2);
    assert_eq!(labels(&state, &["x", "y", "z"]), [Some(Label::Green); 3]);
    undo(&mut state);
    assert_eq!(
        labels(&state, &["x", "y", "z"]),
        [Some(Label::Green), Some(Label::Gray), None]
    );
}

#[test]
fn the_label_of_any_color_comes_off_and_the_tags_stay() {
    let mut state = window(&["x", "y", "z"]);
    wear(&mut state, &["x"], &give(Label::Green));
    wear(&mut state, &["y"], &give(Label::Gray));
    wear(&mut state, &["x"], &add(&["여행"]));
    choose(&mut state, 3);
    let effects = ctrl(&mut state, "0");
    assert_eq!(done(&mut state, &effects).items, 2);
    assert_eq!(labels(&state, &["x", "y", "z"]), [None; 3]);
    assert_eq!(tags(&state, "x"), ["여행"]);
}

#[test]
fn the_row_under_the_cursor_gets_it_when_none_is_selected() {
    let mut state = window(&["x", "y"]);
    // The list was not clicked yet: the cursor is on its first row.
    press(&mut state, &special(Key::DownArrow), NONE);
    let chosen = cursor(&state, LEFT).expect("a cursor");
    let effects = ctrl(&mut state, "2");
    done(&mut state, &effects);
    let worn = labels(&state, &["x", "y"]);
    assert_eq!(worn[chosen], Some(Label::Orange));
    assert_eq!(worn[1 - chosen], None);
    // In an empty folder nothing is asked for.
    let mut state = window(&[]);
    assert_eq!(ctrl(&mut state, "2"), []);
    assert_eq!(ctrl(&mut state, "8"), []);
    assert!(state.modal().is_none());
}

/// Each way to give something, in the active pane.
fn each_way(state: &mut AppState) -> Vec<Vec<Effect>> {
    let keys = ["1", "0", "8"].map(|key| ctrl(state, key));
    let asks = [
        StickerAsk::Label(Some(Label::Red)),
        StickerAsk::Tag(tag("여행")),
        StickerAsk::EditTags,
    ]
    .map(|ask| state.sticker_ask(LEFT, ask));
    keys.into_iter().chain(asks).collect()
}

#[test]
fn nothing_is_labelled_in_an_archive_the_trash_or_on_a_drive() {
    let gone = rf_vfs::TrashItem::at(std::env::temp_dir().join("Trash").join("x"), false);
    let mut computer = window(&["x"]);
    let request = the_load(&computer.go_to(ShellPlace::Computer.path()));
    let drive = Entry::new("drive", EntryKind::Dir);
    computer.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![drive],
    });
    let what = Blocked::Sticker;
    let places = vec![
        (in_archive(), words::archive_blocked(what)),
        (
            in_trash(&[gone]),
            words::shell_blocked(ShellPlace::Trash, what),
        ),
        (computer, words::shell_blocked(ShellPlace::Computer, what)),
    ];
    for (mut state, why) in places {
        state.click_row(LEFT, 0, false, false);
        assert!(why.contains("라벨"), "{why}");
        for effects in each_way(&mut state) {
            assert_eq!(notices(&effects), [why.as_str()]);
            assert_eq!(effects.len(), 1);
        }
        assert!(state.modal().is_none());
        assert_eq!(state.sticker_menu(LEFT), None);
    }
}

#[test]
fn what_is_in_a_collection_is_labelled_where_it_is() {
    let mut state = showing(&["c/x", "d/y", "d/sub/"]);
    choose(&mut state, 3);
    let effects = ctrl(&mut state, "6");
    let [Effect::Stickers(StickerWork::Give(asked))] = &effects[..] else {
        panic!("{effects:?}");
    };
    let in_folder = |folder: &str, names: &[(&str, bool)]| Targets {
        folder: at(folder),
        names: names
            .iter()
            .map(|(name, dir)| ((*name).into(), *dir))
            .collect(),
    };
    let mut targets = asked.targets.to_vec();
    targets.sort_by_key(|one| one.names.len());
    for one in &mut targets {
        one.names.sort();
    }
    assert_eq!(
        targets,
        [
            in_folder("c", &[("x", false)]),
            in_folder("d", &[("sub", true), ("y", false)])
        ]
    );
    assert_eq!(done(&mut state, &effects).items, 3);
    assert_eq!(label_at(state.stickers(), "d/sub"), Some(Label::Purple));
    let menu = state.sticker_menu(LEFT).expect("they can have some");
    assert!(menu.labels[5].1, "all of them have it");
}

/// An item that is not where it was may be another by now: it gets none, and when there is no other, a notice
/// says why.
#[test]
fn an_original_that_is_gone_is_not_labelled() {
    let mut state = showing(&["c/x", "c/y"]);
    let [mut gone, there] = ["c/x", "c/y"].map(|path| {
        row(&Kept {
            path: at(path),
            dir: false,
        })
    });
    gone.missing = Some(Missing::Gone);
    let request = the_load(&state.window_focused());
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![gone, there],
    });
    let row_of = |state: &AppState, path: &str| {
        let tab = state.panes()[LEFT].active_tab();
        let rows = tab.visible().iter();
        let mut paths = rows.map(|row| tab.path_of(row));
        paths.position(|one| one == Some(at(path))).expect("a row")
    };
    let gone = row_of(&state, "c/x");
    state.click_row(LEFT, gone, false, false);
    let effects = ctrl(&mut state, "1");
    assert_eq!(notices(&effects), [words::original_missing(Missing::Gone)]);
    assert_eq!(state.sticker_menu(LEFT), None);
    // With another one beside it, that one gets it.
    choose(&mut state, 2);
    let effects = ctrl(&mut state, "1");
    assert_eq!(done(&mut state, &effects).items, 1);
    assert_eq!(label_at(state.stickers(), "c/y"), Some(Label::Red));
    assert_eq!(label_at(state.stickers(), "c/x"), None);
}

#[test]
fn the_menu_knows_what_all_have() {
    let mut state = window(&["x", "y", "z"]);
    wear(&mut state, &["x", "y"], &give(Label::Red));
    wear(&mut state, &["x", "y"], &add(&["여행"]));
    wear(&mut state, &["x", "z"], &add(&["work"]));
    wear(
        &mut state,
        &["z"],
        &add(&["work", "일", "셋", "넷", "다섯"]),
    );
    let mut names = [const { None }; 7];
    names[0] = Some("중요".to_owned());
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).name_labels(names);
    hear(&mut state, all);
    choose(&mut state, 2);
    let menu = state.sticker_menu(LEFT).expect("they can have some");
    assert_eq!(menu.labels.len(), 7);
    assert_eq!(menu.labels[0], ("중요".to_owned(), true));
    assert!(menu.labels[1..].iter().all(|(_, all)| !all));
    assert!(menu.labelled);
    assert_eq!(menu.tags.len(), 5, "no more than fit");
    let has = |text: &str| {
        let mut tags = menu.tags.iter();
        tags.find(|(tag, _)| tag.text() == text)
            .map(|(_, all)| *all)
    };
    assert_eq!(has("여행"), Some(true));
    assert_eq!(has("work"), Some(false));

    // The tag that all have comes off, and the other goes to all.
    let effects = state.sticker_ask(LEFT, StickerAsk::Tag(tag("여행")));
    done(&mut state, &effects);
    let effects = state.sticker_ask(LEFT, StickerAsk::Tag(tag("work")));
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), ["work"]);
    assert_eq!(tags(&state, "y"), ["work"]);
    assert_eq!(labels(&state, &["x"]), [Some(Label::Red)]);
}

/// The ids of the items of 라벨과 태그 ▸ say what they ask for, whatever the name of the tag.
#[test]
fn an_item_of_the_menu_asks_for_what_its_id_says() {
    let mut asks: Vec<StickerAsk> = Label::ALL
        .into_iter()
        .map(|label| StickerAsk::Label(Some(label)))
        .collect();
    asks.extend([
        StickerAsk::Label(None),
        StickerAsk::EditTags,
        StickerAsk::NameLabels,
        StickerAsk::Tag(tag("label:red")),
        StickerAsk::Tag(tag("tags")),
        StickerAsk::Tag(tag("3학년 2반: 준비")),
    ]);
    for ask in asks {
        assert_eq!(StickerAsk::of(&ask.id()), Some(ask));
    }
    for other in ["open", "label:", "label:pink", "tag:", "collect:tags", ""] {
        assert_eq!(StickerAsk::of(other), None, "{other}");
    }
}

#[test]
fn tags_some_have_stay_unless_touched() {
    let mut state = window(&["x", "y"]);
    wear(&mut state, &["x", "y"], &add(&["여행"]));
    wear(&mut state, &["x"], &add(&["work"]));
    wear(&mut state, &["y"], &add(&["바다"]));
    choose(&mut state, 2);
    open_tags(&mut state);
    assert_eq!(form(&state).items, 2);
    assert_eq!(form(&state).only(), None);
    let was = [
        ("여행", Spread::All),
        ("work", Spread::Some),
        ("바다", Spread::Some),
    ];
    assert_eq!(chips(&state), was);
    // Nothing touched: nothing to do.
    let asks_nothing = state.tags_confirmed();
    assert_eq!(asks_nothing, []);
    assert!(state.modal().is_none());

    // A new one for both; what one of them alone has is for that one alone.
    open_tags(&mut state);
    state.tags_edited("산");
    key(&mut state, TagKey::Add);
    let effects = state.tags_confirmed();
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), ["여행", "work", "산"]);
    assert_eq!(tags(&state, "y"), ["여행", "바다", "산"]);

    // A click on it gives it to both, one more takes it off both, and a third leaves it as it was.
    open_tags(&mut state);
    for spread in [Spread::All, Spread::Taken, Spread::Some] {
        key(&mut state, TagKey::Toggle(1));
        assert_eq!(chips(&state)[1], ("work", spread));
    }
    // A tag of both goes off, and comes back.
    key(&mut state, TagKey::Toggle(0));
    assert_eq!(chips(&state)[0], ("여행", Spread::Taken));
    key(&mut state, TagKey::Toggle(0));
    assert_eq!(chips(&state)[0], ("여행", Spread::All));
    // One that was added here goes with a click.
    state.tags_edited("new");
    key(&mut state, TagKey::Add);
    assert_eq!(chips(&state).len(), 5);
    key(&mut state, TagKey::Toggle(4));
    assert_eq!(chips(&state).len(), 4);
    assert_eq!(state.tags_confirmed(), []);
}

#[test]
fn what_others_gave_meanwhile_stays() {
    let mut state = window(&["x"]);
    wear(&mut state, &["x"], &add(&["여행"]));
    choose(&mut state, 1);
    open_tags(&mut state);
    wear(&mut state, &["x"], &add(&["work"]));
    state.tags_edited("산");
    key(&mut state, TagKey::Add);
    let effects = state.tags_confirmed();
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), ["여행", "work", "산"]);
}

/// A rename of this window or of another one ends.
fn renamed(state: &mut AppState, from: &str, to: &str, by_other: bool) {
    let (from, to) = (at(from), at(to));
    let spec = JobSpec::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let undo = UndoRecord::Renamed { from, to };
    if by_other {
        let mut report = JobReport::new(JobId(7), &spec);
        report.undo = Some(undo);
        let _ = state.other_job_ended(&report);
    } else {
        let end = |report: &mut JobReport| report.undo = Some(undo);
        let _ = finish(state, 7, &spec, words::JobWork::Rename, end);
    }
}

/// The items have other names, or are elsewhere, by the time the button is pressed.
#[test]
fn the_window_is_about_its_items_where_they_are_by_then() {
    for by_other in [false, true] {
        let mut state = window(&["x", "y"]);
        choose(&mut state, 2);
        open_tags(&mut state);
        state.tags_edited("여행,");
        renamed(&mut state, "a/x", "a/new", by_other);
        renamed(&mut state, "a", "moved", by_other);
        let effects = state.tags_confirmed();
        assert_eq!(done(&mut state, &effects).items, 2);
        for (path, tags) in [("moved/new", 1), ("moved/y", 1), ("a/x", 0), ("a/y", 0)] {
            let sticker = state.stickers().at(&at(path));
            let count = sticker.map_or(0, |sticker| sticker.tags.len());
            assert_eq!(count, tags, "{path}, by another window: {by_other}");
        }

        // The one item is called as it is now, in a window that waits behind another one too.
        let mut state = window(&["x"]);
        choose(&mut state, 1);
        open_tags(&mut state);
        let front = state.modal.take();
        state.later.extend(front);
        renamed(&mut state, "a/x", "a/new", by_other);
        state.modal = state.later.pop_front();
        assert_eq!(form(&state).only(), Some(OsStr::new("new")));
    }
}

#[test]
fn the_offers_are_the_used_ones_first() {
    let mut state = window(&["x", "y", "z", "w"]);
    wear(&mut state, &["y", "z", "w"], &add(&["여행"]));
    wear(&mut state, &["y", "z"], &add(&["work", "여름"]));
    wear(&mut state, &["y"], &add(&["가", "나", "Werk", "world"]));
    choose(&mut state, 1);
    open_tags(&mut state);
    assert_eq!(offers(&state)[..3], ["여행", "work", "여름"]);
    assert_eq!(offers(&state).len(), 5, "no more than fit");
    // What is typed is looked for anywhere in them, in any case.
    state.tags_edited("W");
    assert_eq!(offers(&state), ["work", "Werk", "world"]);
    state.tags_edited("#OR");
    assert_eq!(offers(&state), ["work", "world"]);
    // The keyed one is given with Enter, and it is not offered again.
    key(&mut state, TagKey::Down);
    key(&mut state, TagKey::Down);
    assert_eq!(form(&state).at, Some(1));
    let takes = form(&state).takes;
    key(&mut state, TagKey::Add);
    assert_eq!(chips(&state), [("world", Spread::All)]);
    assert_eq!(form(&state).text, "");
    assert_ne!(form(&state).takes, takes, "the field is emptied");
    assert!(!offers(&state).contains(&"world"));
    // So is a clicked one.
    key(&mut state, TagKey::Offer(0));
    assert_eq!(
        chips(&state),
        [("world", Spread::All), ("여행", Spread::All)]
    );
    // Down from the last one and up from the first one go back to the field.
    let count = offers(&state).len();
    key(&mut state, TagKey::Up);
    assert_eq!(form(&state).at, Some(count - 1));
    key(&mut state, TagKey::Down);
    assert_eq!(form(&state).at, None);
}

#[test]
fn enter_on_an_empty_field_confirms() {
    let mut state = window(&["x"]);
    choose(&mut state, 1);
    open_tags(&mut state);
    state.tags_edited(" #여행 ");
    key(&mut state, TagKey::Add);
    assert!(state.modal().is_some(), "the first Enter gives the tag");
    assert_eq!(chips(&state), [("여행", Spread::All)]);
    state.tags_edited("  ");
    let effects = state.tag_key(TagKey::Add);
    assert!(state.modal().is_none());
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), ["여행"]);
    // The button takes what is still in the field along.
    open_tags(&mut state);
    state.tags_edited("work");
    let effects = state.tags_confirmed();
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), ["여행", "work"]);
}

/// So it does with the tag that the arrows chose, as Enter in the field would: not with what was typed to
/// find it.
#[test]
fn the_button_gives_the_tag_that_is_chosen() {
    let mut state = window(&["x", "y"]);
    wear(&mut state, &["y"], &add(&["여행"]));
    for typed in ["여", ""] {
        choose(&mut state, 1);
        open_tags(&mut state);
        state.tags_edited(typed);
        key(&mut state, TagKey::Down);
        let effects = state.tags_confirmed();
        assert!(state.modal().is_none());
        done(&mut state, &effects);
        assert_eq!(tags(&state, "x"), ["여행"], "{typed}");
        undo(&mut state);
    }
    // While it cannot be given, the window stays and says why.
    open_tags(&mut state);
    let all: Vec<String> = (0..MOST_TAGS).map(|number| format!("t{number}")).collect();
    state.tags_edited(&(all.join(",") + ","));
    key(&mut state, TagKey::Down);
    assert_eq!(state.tags_confirmed(), []);
    assert_eq!(form(&state).problem, Some(TagProblem::TooMany));
}

#[test]
fn a_comma_makes_two_tags() {
    let mut state = window(&["x"]);
    choose(&mut state, 1);
    open_tags(&mut state);
    state.tags_edited("여행");
    let takes = form(&state).takes;
    state.tags_edited("여행,");
    assert_eq!(chips(&state), [("여행", Spread::All)]);
    assert_eq!(form(&state).text, "");
    assert_ne!(form(&state).takes, takes);
    // A pasted line, with what an East Asian keyboard has for a comma; the last one is still typed.
    state.tags_edited("work, 바다\u{ff0c} 여행 ,산");
    assert_eq!(
        chips(&state),
        ["여행", "work", "바다"].map(|text| (text, Spread::All))
    );
    assert_eq!(form(&state).text, "산");
    key(&mut state, TagKey::Add);
    assert_eq!(chips(&state).len(), 4);
}

#[test]
fn backspace_in_an_empty_field_takes_the_last_one() {
    let mut state = window(&["x"]);
    wear(&mut state, &["x"], &add(&["여행"]));
    choose(&mut state, 1);
    open_tags(&mut state);
    state.tags_edited("work");
    key(&mut state, TagKey::Back);
    assert_eq!(form(&state).text, "work", "the field's own");
    key(&mut state, TagKey::Add);
    key(&mut state, TagKey::Back);
    assert_eq!(chips(&state), [("여행", Spread::All)]);
    key(&mut state, TagKey::Back);
    assert_eq!(chips(&state), [("여행", Spread::Taken)]);
    key(&mut state, TagKey::Back);
    assert_eq!(chips(&state), [("여행", Spread::Taken)], "not back again");
    let effects = state.tags_confirmed();
    done(&mut state, &effects);
    assert_eq!(tags(&state, "x"), [""; 0]);
}

#[test]
fn what_is_no_tag_says_why_and_the_window_stays() {
    let mut state = window(&["x"]);
    choose(&mut state, 1);
    open_tags(&mut state);
    let long = "가".repeat(LONGEST_TAG + 1);
    state.tags_edited(&long);
    assert_eq!(form(&state).problem, None, "not while it is typed");
    assert_eq!(state.tags_confirmed(), []);
    assert_eq!(form(&state).problem, Some(TagProblem::TooLong));
    assert_eq!(form(&state).text, long);
    state.tags_edited("가");
    assert_eq!(form(&state).problem, None);
    // No more than an item can have.
    let all: Vec<String> = (0..MOST_TAGS).map(|number| format!("t{number}")).collect();
    state.tags_edited(&(all.join(",") + ","));
    assert_eq!(chips(&state).len(), MOST_TAGS);
    state.tags_edited("one more");
    key(&mut state, TagKey::Add);
    assert_eq!(form(&state).problem, Some(TagProblem::TooMany));
    assert_eq!(chips(&state).len(), MOST_TAGS);
    assert_eq!(form(&state).text, "one more");
}

#[test]
fn one_undo_for_the_dialog() {
    let mut state = window(&["x", "y"]);
    wear(&mut state, &["x"], &add(&["work"]));
    choose(&mut state, 2);
    open_tags(&mut state);
    state.tags_edited("여행,산,");
    key(&mut state, TagKey::Toggle(0));
    key(&mut state, TagKey::Toggle(0));
    assert_eq!(chips(&state)[0], ("work", Spread::Taken));
    let effects = state.tags_confirmed();
    assert_eq!(done(&mut state, &effects).items, 2);
    assert_eq!(tags(&state, "x"), ["여행", "산"]);
    assert_eq!(state.undoes(), Some(Said::Tags));
    undo(&mut state);
    assert_eq!(tags(&state, "x"), ["work"]);
    assert_eq!(tags(&state, "y"), [""; 0]);
    assert!(!state.can_undo());
}

#[test]
fn esc_leaves_all_as_it_is() {
    let mut state = window(&["x"]);
    choose(&mut state, 1);
    open_tags(&mut state);
    state.tags_edited("여행,");
    state.dialog_cancelled();
    assert!(state.modal().is_none());
    assert!(state.stickers().is_empty());
    // What comes late of it does nothing.
    state.tags_edited("work");
    assert_eq!(state.tag_key(TagKey::Add), []);
    assert_eq!(state.tags_confirmed(), []);
    assert_eq!(state.label_names_confirmed(), []);
    // While a window is open, no key gives a label.
    open_tags(&mut state);
    assert_eq!(
        state.sticker_ask(LEFT, StickerAsk::Label(Some(Label::Red))),
        []
    );
}

#[test]
fn the_labels_get_names() {
    let mut state = window(&["x"]);
    let mut all = Arc::clone(state.stickers());
    let old = "나".repeat(LONGEST_LABEL_NAME + 5);
    let mut before = [const { None }; 7];
    before[1] = Some("작업".to_owned());
    before[2] = Some(old.clone());
    Arc::make_mut(&mut all).name_labels(before);
    hear(&mut state, all);
    // It is about no item: it opens from any menu, also where nothing is chosen.
    assert_eq!(state.sticker_ask(LEFT, StickerAsk::NameLabels), []);
    assert_eq!(names(&state).texts[..3], ["", "작업", old.as_str()]);
    assert!(
        names(&state).can_confirm(),
        "one that was longer before stays"
    );
    assert_eq!(state.label_names_confirmed(), []);
    assert!(state.modal().is_none());

    state.sticker_ask(LEFT, StickerAsk::NameLabels);
    state.label_name_edited(Label::Red, &"가".repeat(LONGEST_LABEL_NAME + 1));
    assert!(names(&state).is_wrong(Label::Red));
    assert_eq!(state.label_names_confirmed(), []);
    assert!(state.modal().is_some());
    state.label_name_edited(Label::Red, " 중요 ");
    state.label_name_edited(Label::Orange, "  ");
    let effects = state.label_names_confirmed();
    assert!(state.modal().is_none());
    assert_eq!(
        effects,
        [Effect::Stickers(StickerWork::Name(vec![
            (Label::Red, Some("중요".to_owned())),
            (Label::Orange, None)
        ]))],
        "the others keep what another window may call them by now"
    );
}

/// What there was no room for is told, and all else shows itself.
#[test]
fn a_notice_tells_what_had_no_room() {
    let mut state = window(&["x"]);
    let gave = |said, over| Gave {
        said,
        changed: Changed { items: 3, over },
        stamp: Some(1),
        told: None,
        renamed: None,
    };
    assert!(!gave(Said::Tags, 0).is_to_tell());
    assert_eq!(state.stickers_given(&gave(Said::Tags, 0)), []);
    for what in [Said::Label, Said::Tags] {
        let effects = state.stickers_given(&gave(what, 2));
        assert_eq!(notices(&effects), [words::stickers_over(what, 2)]);
    }
}
