//! The lists of all that has one label or one tag (META), wherever it is: what is done to their rows, what goes
//! into them, what their rows of the sidebar do, and what follows a tag that has another name.

use std::ffi::OsStr;

use rf_core::Missing;
use rf_jobs::{DeleteMethod, JobSpec};
use rf_platform::clipboard::DropEffect;
use rf_platform::shell::{AppVerb, SystemMenuChoice};

use super::clipboard::{files, the_work};
use super::collections::{asks_a_job, at, delete, item, notices, row};
use super::drag::two_panes;
use super::favorites::with_places;
use super::jobs::{finish, trashed};
use super::nav::{drive, temp};
use super::*;
use crate::dialogs::Modal;
use crate::format::{location_text, place_text};
use crate::gathered::{Source, away_folder, wearing_path};
use crate::jobs::JobEffect;
use crate::keys::{Command, TreeKey};
use crate::pick::Validity;
use crate::settings::{PhotoSettings, Settings};
use crate::state::{CollectionAsk, Originals, SIDEBAR_TAGS, ToOriginals};
use crate::stickers::disks::DiskSeen;
use crate::stickers::meet::Met;
use crate::stickers::past::Said;
use crate::stickers::tests::{add, give, items, label_at, tag};
use crate::stickers::{Label, Proof, Stickers, Wears};
use crate::words::{self, Blocked, JobWork};

const RED: Wears = Wears::Label(Label::Red);

fn trip() -> Wears {
    Wears::Tag(tag("여행"))
}

/// The red items `1.txt` and `2.txt` of `c` and `3.txt` of `d`, the last of which has the tag `여행` too.
fn worn() -> Stickers {
    let mut all = Stickers::default();
    all.change(&items("c", &["1.txt", "2.txt"]), &give(Label::Red));
    all.change(&items("d", &["3.txt"]), &give(Label::Red));
    all.change(&items("d", &["3.txt"]), &add(&["여행"]));
    all
}

/// The panes of [`two_panes`], the left one of which lists what of `all` wears `what`.
fn showing(all: Stickers, what: &Wears) -> AppState {
    let mut state = two_panes();
    hear(&mut state, Arc::new(all));
    let effects = state.go_to(wearing_path(what));
    answer(&mut state, effects);
    state
}

/// The window hears of `all`, as it does of each change.
fn hear(state: &mut AppState, all: Arc<Stickers>) -> Vec<Effect> {
    let mut effects = state.set_stickers(all);
    state.settle_views(&mut effects);
    effects
}

/// Answers the load of such a list among `effects` with what there is, as a worker that finds it all.
fn answer(state: &mut AppState, effects: Vec<Effect>) {
    answer_without(state, effects, |_| false);
}

/// [`answer`] of a worker that has heard nothing of the disks of the items for which `is_silent` holds.
fn answer_without(
    state: &mut AppState,
    mut effects: Vec<Effect>,
    is_silent: impl Fn(&VPath) -> bool,
) {
    state.settle_views(&mut effects);
    let request = the_load(&effects);
    let Some(Source::Wearing(stickers, what)) = request.kept else {
        panic!("no list of a label: {:?}", request.kept);
    };
    let rows = stickers.0.wearers(&what).into_iter().map(|wearer| {
        let mut entry = row(&wearer.kept);
        if !wearer.here || is_silent(&wearer.kept.path) {
            entry.name = stickers.0.away_name(&wearer);
            entry.missing = Some(Missing::Offline);
        }
        entry
    });
    let (generation, rows) = (request.generation, rows.collect());
    let _ = state.loaded(LoadEvent::Wearing {
        generation,
        stickers,
    });
    let _ = state.loaded(LoadEvent::Listed {
        generation,
        entries: rows,
    });
    let _ = hear(state, Arc::clone(state.stickers()));
}

/// Does to the labels and tags what the one of `effects` asks for, as the window does. What the window makes of
/// that.
fn done(state: &mut AppState, effects: &[Effect]) -> Vec<Effect> {
    let mut all = Arc::clone(state.stickers());
    let gave = match effects {
        [Effect::Stickers(StickerWork::Give(asked))] => asked.do_to(Arc::make_mut(&mut all)),
        [Effect::Stickers(StickerWork::Everywhere(asked))] => asked.do_to(Arc::make_mut(&mut all)),
        _ => panic!("nothing to do: {effects:?}"),
    };
    let mut effects = Vec::new();
    if let Some((from, to)) = &gave.renamed {
        effects.extend(state.tag_follows(Arc::clone(&all), from, to, false));
    }
    effects.extend(hear(state, all));
    if gave.is_to_tell() {
        effects.extend(state.stickers_given(&gave));
    }
    effects
}

/// Ctrl+Z, which is to be about labels and tags, and what the window makes of it.
fn undo(state: &mut AppState) -> Vec<Effect> {
    let effects = press(state, "z", CTRL).expect("a command of the window");
    let [
        Effect::TurnStickers {
            again: false,
            order,
            ..
        },
    ] = effects[..]
    else {
        panic!("another undo: {effects:?}");
    };
    let mut all = Arc::clone(state.stickers());
    let turned = Arc::make_mut(&mut all).turn(false, order);
    let turned = turned.expect("a step");
    let mut effects = Vec::new();
    if let Some((had, has)) = &turned.renamed {
        effects.extend(state.tag_follows(Arc::clone(&all), had, has, false));
    }
    effects.extend(hear(state, all));
    effects.extend(state.stickers_turned(&turned, false));
    effects
}

/// The names of the rows of the left pane.
fn names(state: &AppState) -> Vec<String> {
    let shown = state.panes()[LEFT].active_tab().visible();
    let names = shown.iter().map(|row| row.shown_name().to_string_lossy());
    names.map(std::borrow::Cow::into_owned).collect()
}

fn location(state: &AppState, side: usize) -> &VPath {
    state.panes()[side].active_tab().location()
}

fn looks_to_give(effects: &[Effect]) -> ToGive {
    match effects {
        [Effect::LookToGive(asked)] => asked.clone(),
        other => panic!("nothing to look at: {other:?}"),
    }
}

/// What the disks are asked of before something is done to it.
fn asks_of_originals(effects: &[Effect]) -> Originals {
    match effects {
        [Effect::AskOriginals(asked)] => asked.clone(),
        other => panic!("no disk is asked: {other:?}"),
    }
}

/// The names of the places of the sidebar.
fn places(state: &AppState) -> Vec<&str> {
    let places = state.places().iter();
    places.map(|place| place.label.as_str()).collect()
}

/// The cursor of the sidebar's keys goes to the row `label`.
fn to_row(state: &mut AppState, label: &str) {
    press(state, &special(Key::F6), NONE).expect("a shortcut");
    let rows = state.tree().rows();
    let row = rows.iter().position(|row| row.label == label);
    let row = row.unwrap_or_else(|| panic!("no row {label}"));
    for _ in 0..rows.len() + 20 {
        state.tree_key(TreeKey::Up);
    }
    while state.tree_cursor_row() != Some(row) {
        let before = (state.tree_cursor_row(), state.recent_cursor());
        state.tree_key(TreeKey::Down);
        assert_ne!(before, (state.tree_cursor_row(), state.recent_cursor()));
    }
}

#[test]
fn delete_takes_the_label_off_and_leaves_the_file() {
    let mut state = showing(worn(), &RED);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt"]);
    state.click_row(LEFT, 1, false, false);
    state.click_row(LEFT, 2, true, false);

    let asked = delete(&mut state);

    assert!(!asks_a_job(&asked), "{asked:?}");
    let effects = done(&mut state, &asked);
    assert!(!asks_a_job(&effects), "{effects:?}");
    assert!(loads(&effects).is_empty(), "the rows go without a listing");
    assert_eq!(names(&state), ["1.txt"]);
    assert_eq!(
        notices(&effects),
        ["항목 2개에서 ‘빨강’ 라벨을 뗐습니다. 원본은 그대로입니다"]
    );
    // The tag that one of them has is another matter.
    let left = state.stickers().at(&at("d/3.txt")).expect("the tag");
    assert!(left.label.is_none() && left.wears(&trip()));

    // For good it deletes nothing at all.
    state.click_row(LEFT, 0, false, false);
    let effects = press(&mut state, &special(Key::Delete), SHIFT).expect("a command");
    assert_eq!(
        effects,
        [Effect::Notice(words::worn_deletes_nothing(Said::Label))]
    );

    // One undo brings all of it back.
    let effects = undo(&mut state);
    assert!(!asks_a_job(&effects), "{effects:?}");
    answer(&mut state, effects);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt"]);
}

/// An item may have got another label since the list was made, or one may wait for a worker that was asked for
/// before: Delete here is about the label of the list alone.
#[test]
fn delete_leaves_the_other_label_that_an_item_has_by_then() {
    let mut state = showing(worn(), &RED);
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 1, true, false);
    let asked = delete(&mut state);
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).change(&items("c", &["1.txt"]), &give(Label::Blue));
    let _ = hear(&mut state, all);

    let effects = done(&mut state, &asked);

    assert_eq!(label_at(state.stickers(), "c/1.txt"), Some(Label::Blue));
    assert_eq!(label_at(state.stickers(), "c/2.txt"), None);
    assert_eq!(
        notices(&effects),
        ["항목 1개에서 ‘빨강’ 라벨을 뗐습니다. 원본은 그대로입니다"]
    );
}

/// The notice after it has a button that undoes it, until something else was done.
#[test]
fn the_notice_undoes_what_it_tells_of() {
    let mut state = showing(worn(), &trip());
    state.click_row(LEFT, 0, false, false);
    let asked = delete(&mut state);
    let effects = done(&mut state, &asked);
    let token = |effects: &[Effect]| {
        effects.iter().find_map(|effect| match effect {
            Effect::Toast { token, action, .. } => {
                assert_eq!(action, words::undo_action());
                Some(*token)
            }
            _ => None,
        })
    };
    let toast = token(&effects).expect("a notice with a button");
    let effects = state.toast_clicked(toast);
    assert!(
        matches!(effects[..], [Effect::TurnStickers { again: false, .. }]),
        "{effects:?}"
    );
}

#[test]
fn what_is_gone_loses_its_label_too() {
    let mut state = showing(on_a_stick_that_left(worn()), &RED);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt", "4.txt"]);
    let mut gone = row(&item("c/2.txt"));
    gone.missing = Some(Missing::Gone);
    let generation = state.panes()[LEFT].active_tab().generation();
    let _ = state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![rf_vfs::Change::Upsert(gone)],
    });
    assert!(state.lists_missing(LEFT));

    // All that is gone, but nothing of the stick.
    let asked = state.collection_menu(&CollectionAsk::TakeOutMissing);
    let _ = done(&mut state, &asked);
    assert_eq!(names(&state), ["1.txt", "3.txt", "4.txt"]);
    assert!(!state.lists_missing(LEFT));
    // What is chosen of it does.
    state.click_row(LEFT, 2, false, false);
    let asked = delete(&mut state);
    let effects = done(&mut state, &asked);
    assert_eq!(names(&state), ["1.txt", "3.txt"]);
    assert_eq!(notices(&effects).len(), 1);
    assert_eq!(state.stickers().count(&RED), 2);
}

/// The red item `4.txt` of `e` of a stick that is not there any more, as another is at its place.
fn on_a_stick_that_left(all: Stickers) -> Stickers {
    left_with_a_stick(all, "4.txt")
}

/// [`on_a_stick_that_left`], of the item `name`.
fn left_with_a_stick(mut all: Stickers, name: &str) -> Stickers {
    let disk = |id: &str| DiskSeen::new(Some(id.to_owned()), at("e"), true);
    all.disk_seen(&disk("one"));
    all.change(&items("e", &[name]), &give(Label::Red));
    // A worker has looked at it.
    all.meet_them(vec![Met::Renewed {
        path: at("e").join(name).expect("a name"),
        proof: Proof::default(),
        as_of: None,
    }]);
    all.disk_seen(&disk("two"));
    all
}

/// The row of an item whose disk is not there is no path: nothing reaches the file that is at its place on
/// another disk.
#[test]
fn nothing_is_done_to_a_file_of_another_disk() {
    let mut state = showing(on_a_stick_that_left(Stickers::default()), &RED);
    let tab = state.panes()[LEFT].active_tab();
    let shown = &tab.visible()[0];
    assert_eq!(tab.path_of(shown), None);
    let folder = at("e");
    let folder = folder.as_local().expect("a local path");
    assert_eq!(
        away_folder(&shown.name).as_deref(),
        Some(&*folder.to_string_lossy())
    );
    state.click_row(LEFT, 0, false, false);

    let opened = press(&mut state, &special(Key::Return), NONE).expect("a command");
    assert_eq!(
        opened,
        [Effect::Notice(
            words::original_missing(Missing::Offline).to_owned()
        )]
    );
    let trashed = state.collection_menu(&CollectionAsk::TrashOriginals);
    assert!(
        !trashed
            .iter()
            .any(|effect| matches!(effect, Effect::CheckTrash { .. } | Effect::Job(_))),
        "{trashed:?}"
    );
    let copied = press(&mut state, "c", CTRL).expect("a command");
    assert!(
        !copied
            .iter()
            .any(|effect| matches!(effect, Effect::Clipboard(_))),
        "{copied:?}"
    );
    state.press_row(LEFT, 0, false, false);
    let list = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    let id = state.drag_id();
    assert_eq!(state.drop_items(id, list), []);
}

/// As in a folder: a question comes first where there is no trash.
#[test]
fn trash_originals_asks_and_trashes() {
    let mut state = showing(worn(), &RED);
    state.click_row(LEFT, 2, false, false);
    let effects = state.collection_menu(&CollectionAsk::TrashOriginals);
    let paths = vec![at("d/3.txt")];
    let asked = asks_of_originals(&effects);
    assert_eq!((&asked.what, &asked.paths), (&RED, &paths));
    assert_eq!(asked.todo, ToOriginals::Trash { left_out: 0 });
    let to_trash = Effect::CheckTrash {
        paths: paths.clone(),
    };
    assert_eq!(state.originals_asked(&asked, paths.clone()), [to_trash]);
    let deletes = |effects: &[Effect], how: DeleteMethod| {
        effects.iter().any(|effect| {
            matches!(effect, Effect::Job(JobEffect::Submit { spec: JobSpec::Delete(spec), .. })
                if spec.paths == paths && spec.method == how)
        })
    };
    let effects = state.trash_checked(Vec::new(), paths.clone());
    assert!(!asks_a_job(&effects), "{effects:?}");
    assert!(matches!(state.modal(), Some(Modal::Confirm(_))));
    let effects = state.confirm_accepted();
    assert!(deletes(&effects, DeleteMethod::Permanent), "{effects:?}");

    let effects = state.trash_checked(paths.clone(), Vec::new());
    assert!(deletes(&effects, DeleteMethod::Trash), "{effects:?}");
    // The label is another matter: an undo of the delete brings the item back with it.
    assert_eq!(label_at(state.stickers(), "d/3.txt"), Some(Label::Red));
}

/// The stick of an item was changed for another one since the list was made, which nothing tells it.
#[test]
fn what_another_disk_has_in_the_place_is_not_opened_or_trashed() {
    let missing = Effect::Notice(words::original_missing(Missing::Offline).to_owned());
    let says_so = |effects: &[Effect]| {
        assert!(effects.contains(&missing), "{effects:?}");
        // The list is made again.
        assert_eq!(the_load(effects).path, wearing_path(&RED));
        assert!(!asks_a_job(effects), "{effects:?}");
        let does = effects
            .iter()
            .any(|effect| matches!(effect, Effect::CheckTrash { .. } | Effect::OpenFile(_)));
        assert!(!does, "{effects:?}");
    };
    let file = at("d/3.txt");
    let mut state = showing(worn(), &RED);
    state.click_row(LEFT, 2, false, false);
    let effects = state.collection_menu(&CollectionAsk::TrashOriginals);
    let asked = asks_of_originals(&effects);
    says_so(&state.originals_asked(&asked, Vec::new()));

    let mut state = showing(worn(), &RED);
    let effects = state.open_row(LEFT, 2);
    let asked = asks_of_originals(&effects);
    assert_eq!(asked.paths, std::slice::from_ref(&file));
    says_so(&state.originals_asked(&asked, Vec::new()));
    let opened = state.originals_asked(&asked, vec![file.clone()]);
    assert_eq!(opened, [Effect::OpenFile(file.clone())]);

    state.click_row(LEFT, 2, false, false);
    let effects = state.open_in_app();
    let asked = asks_of_originals(&effects);
    assert_eq!(asked.todo, ToOriginals::OpenInApp);
    says_so(&state.originals_asked(&asked, Vec::new()));
    let opened = state.originals_asked(&asked, vec![file.clone()]);
    assert_eq!(opened, [Effect::OpenFile(file)]);
}

/// Neither does Enter show a folder that another disk has in the place, nor where a link there leads, nor a
/// picture.
#[test]
fn a_folder_a_link_or_a_picture_of_another_disk_is_not_shown() {
    let missing = Effect::Notice(words::original_missing(Missing::Offline).to_owned());
    let list = wearing_path(&RED);
    let window = || {
        let mut all = Stickers::default();
        let names = ["docs/", "link", "photo.jpg"];
        all.change(&items("c", &names), &give(Label::Red));
        let mut state = showing(all, &RED);
        let generation = state.panes()[LEFT].active_tab().generation();
        let mut link = row(&item("c/link"));
        link.kind = EntryKind::Symlink;
        let _ = state.loaded(LoadEvent::Changes {
            generation,
            changes: vec![rf_vfs::Change::Upsert(link)],
        });
        state.set_photo_settings(PhotoSettings {
            on_open: true,
            ..PhotoSettings::default()
        });
        state
    };
    for (row, path) in [(0, "c/docs"), (1, "c/link"), (2, "c/photo.jpg")] {
        let (mut state, path) = (window(), at(path));
        state.click_row(LEFT, row, false, false);
        let asked = asks_of_originals(&state.open_row(LEFT, row));
        assert_eq!((&asked.what, &asked.paths), (&RED, &vec![path.clone()]));
        // Nothing has happened yet, and nothing does when it is another disk.
        assert_eq!(location(&state, LEFT), &list);
        let effects = state.originals_asked(&asked, Vec::new());
        assert!(effects.contains(&missing), "{effects:?}");
        assert_eq!(the_load(&effects).path, list, "the list is made again");
        assert_eq!(loads(&effects).len(), 1, "{effects:?}");
        assert_eq!(location(&state, LEFT), &list);

        let mut state = window();
        state.click_row(LEFT, row, false, false);
        let asked = asks_of_originals(&state.open_row(LEFT, row));
        let generation = state.panes()[LEFT].active_tab().generation();
        let effects = state.originals_asked(&asked, vec![path.clone()]);
        match row {
            0 => {
                assert_eq!(the_load(&effects).path, path);
                assert_eq!(location(&state, LEFT), &path);
            }
            1 => {
                let link = path;
                assert_eq!(effects, [Effect::Follow { generation, link }]);
            }
            _ => assert_eq!(shown_photos(&effects), (vec![path], 0)),
        }
    }

    // Who has gone on meanwhile stays there.
    for row in [0, 1] {
        let mut state = window();
        let asked = asks_of_originals(&state.open_row(LEFT, row));
        let _ = state.go_to(folder("a"));
        assert_eq!(state.originals_asked(&asked, asked.paths.clone()), []);
        assert_eq!(location(&state, LEFT), &folder("a"));
    }
}

/// The photos that the viewer opens with, and the one it is at.
fn shown_photos(effects: &[Effect]) -> (Vec<VPath>, usize) {
    let [Effect::ShowPhotos(photos)] = effects else {
        panic!("the viewer opens: {effects:?}");
    };
    let all = (0..photos.count()).filter_map(|index| photos.get(index).cloned());
    (all.collect(), photos.at())
}

/// The photo viewer goes through the pictures that are there.
#[test]
fn a_picture_of_an_absent_disk_keeps_no_other_from_the_viewer() {
    let mut all = left_with_a_stick(Stickers::default(), "0.jpg");
    all.change(&items("f", &["1.jpg", "2.jpg"]), &give(Label::Red));
    let mut state = showing(all, &RED);
    assert_eq!(names(&state), ["0.jpg", "1.jpg", "2.jpg"]);
    let view = |state: &mut AppState| {
        let effects = state.key(Command::View, NONE, Paging::rows(10), Instant::now());
        effects.expect("the panes' key")
    };
    let there = vec![at("f/1.jpg"), at("f/2.jpg")];
    for (row, at) in [(1, 0), (2, 1)] {
        state.click_row(LEFT, row, false, false);
        let asked = asks_of_originals(&view(&mut state));
        assert_eq!(asked.paths, there[at..=at]);
        let effects = state.originals_asked(&asked, asked.paths.clone());
        assert_eq!(shown_photos(&effects), (there.clone(), at));
    }
    // With all three chosen it goes through the two.
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 2, false, true);
    let asked = asks_of_originals(&view(&mut state));
    let effects = state.originals_asked(&asked, asked.paths.clone());
    assert_eq!(shown_photos(&effects).0, there);
    // The one that is not there says so itself, and no other shows for it.
    state.click_row(LEFT, 0, false, false);
    let missing = words::original_missing(Missing::Offline).to_owned();
    assert_eq!(view(&mut state), [Effect::Notice(missing)]);
}

/// What is chosen of a disk that is not there cannot go to the trash, which is told.
#[test]
fn the_trash_tells_of_what_it_leaves() {
    let missing = words::original_missing(Missing::Offline);
    let mut state = showing(on_a_stick_that_left(worn()), &RED);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt", "4.txt"]);
    state.click_row(LEFT, 3, false, false);
    let effects = state.collection_menu(&CollectionAsk::TrashOriginals);
    assert_eq!(effects, [Effect::Notice(missing.to_owned())]);

    state.click_row(LEFT, 1, false, true);
    let effects = state.collection_menu(&CollectionAsk::TrashOriginals);
    let asked = asks_of_originals(&effects);
    let paths = vec![at("c/2.txt"), at("d/3.txt")];
    assert_eq!(asked.paths, paths);
    let effects = state.originals_asked(&asked, paths.clone());
    let left = |count: usize| {
        let of = "원본이 있는 드라이브나 서버에 연결되어 있지 않아 그대로 두었습니다";
        format!("항목 {count}개는 {of}")
    };
    let told = Effect::Notice(left(1));
    assert_eq!(effects, [Effect::CheckTrash { paths }, told]);
    // The stick of another one went since the list was made, which is made again.
    let there = vec![at("c/2.txt")];
    let effects = state.originals_asked(&asked, there.clone());
    assert!(effects.contains(&Effect::Notice(left(2))), "{effects:?}");
    assert_eq!(the_load(&effects).path, wearing_path(&RED));

    // The notice of what went takes the place of that one, and says it too: this once.
    let done = words::trash_done(1, 0);
    for told in [format!("{done} · {}", left(2)), done] {
        let effects = state.trash_checked(there.clone(), Vec::new());
        let [Effect::Job(JobEffect::Submit { spec, .. })] = &effects[..] else {
            panic!("a job: {effects:?}");
        };
        let effects = finish(&mut state, 1, spec, JobWork::Trash, |report| {
            report.undo = Some(trashed(&there));
        });
        let notices = effects.iter().filter_map(|effect| match effect {
            Effect::Toast { text, .. } => Some(text.clone()),
            _ => None,
        });
        assert_eq!(notices.collect::<Vec<_>>(), [told]);
    }
}

/// The system's own menu deletes no more than the keys do.
#[test]
fn the_menu_of_the_system_deletes_nothing_for_good() {
    let mut state = showing(worn(), &RED);
    state.offer_system_menu(true);
    let mut chosen = |permanent| {
        state.click_row(LEFT, 2, false, false);
        let effects = state.key(Command::SystemMenu, NONE, Paging::rows(10), Instant::now());
        let effects = effects.expect("a command of the window");
        let Some(Effect::SystemMenu(ask)) = effects.last() else {
            panic!("no menu: {effects:?}");
        };
        let verb = SystemMenuChoice::App(AppVerb::Delete { permanent });
        let effects = state.system_menu_chosen(ask.token, verb);
        assert_eq!(state.modal(), None);
        effects
    };
    let nothing = words::worn_deletes_nothing(Said::Label);
    assert_eq!(chosen(true), [Effect::Notice(nothing)]);
    // To the trash it is the original that goes, as the menu is of that, once its disk was asked.
    let asked = asks_of_originals(&chosen(false));
    assert_eq!(asked.todo, ToOriginals::Trash { left_out: 0 });
}

/// A disk that takes its time to answer shows as not connected until it does. What was chosen of it stays so,
/// and so does the cursor.
#[test]
fn what_is_chosen_stays_so_while_a_disk_wakes_up() {
    let mut state = showing(worn(), &RED);
    let chosen = |state: &AppState| {
        let tab = state.panes()[LEFT].active_tab();
        let selection = tab.selection();
        (selection.indices(tab.visible()), selection.user_cursor())
    };
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 2, true, false);
    assert_eq!(chosen(&state), (vec![0, 2], Some(2)));

    let effects = state.window_focused();
    answer_without(&mut state, effects, |path| *path == at("d/3.txt"));

    let tab = state.panes()[LEFT].active_tab();
    let asleep = tab.visible()[2].clone();
    assert_eq!(asleep.missing, Some(Missing::Offline));
    assert_eq!(chosen(&state), (vec![0, 2], Some(2)));
    // It is asked for again before the disk answers, which it does then.
    let effects = state.window_focused();
    answer_without(&mut state, effects, |path| *path == at("d/3.txt"));
    let generation = state.panes()[LEFT].active_tab().generation();
    let _ = state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![
            rf_vfs::Change::Removed(asleep.name.clone()),
            rf_vfs::Change::Upsert(row(&item("d/3.txt"))),
        ],
    });
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.visible()[2].missing, None);
    assert_eq!(chosen(&state), (vec![0, 2], Some(2)));
    // And at once when it is awake as the list is made.
    let effects = state.window_focused();
    answer_without(&mut state, effects, |path| *path == at("d/3.txt"));
    let effects = state.window_focused();
    answer(&mut state, effects);
    assert_eq!(chosen(&state), (vec![0, 2], Some(2)));
}

#[test]
fn a_drop_on_a_label_gives_it_and_moves_nothing() {
    let mut state = showing(worn(), &RED);
    let list = DropSpot::Pane {
        side: LEFT,
        row: None,
    };
    state.press_row(RIGHT, 1, false, false);
    let id = state.drag_id();
    let gives = Hover::Gives {
        what: RED,
        name: "빨강".to_owned(),
    };
    assert_eq!(state.drop_hover(id, list), gives);
    let effects = state.drop_items(id, list);
    assert!(!asks_a_job(&effects), "{effects:?}");
    let asked = looks_to_give(&effects);
    assert_eq!((&asked.what, &asked.paths), (&RED, &vec![at("b/y.txt")]));
    let asked = state.looked_to_give(asked, vec![item("b/y.txt")], 0);
    let effects = done(&mut state, &asked);
    assert_eq!(label_at(state.stickers(), "b/y.txt"), Some(Label::Red));
    assert_eq!(notices(&effects), ["‘빨강’ 라벨을 항목 1개에 붙였습니다"]);
    answer(&mut state, effects);
    // The list is in the order of the folders.
    assert_eq!(names(&state), ["y.txt", "1.txt", "2.txt", "3.txt"]);

    // It has it now, and a row of the list has it already.
    state.press_row(RIGHT, 1, false, false);
    let id = state.drag_id();
    let refused = Hover::Refused(Validity::Worn(Said::Label));
    assert_eq!(state.drop_hover(id, list), refused);
    assert!(!asks_a_job(&state.drop_items(id, list)));

    // A row of the sidebar takes items of any folder, and those of another app.
    state.set_places(&[drive("디스크", &temp())]);
    let rows = state.tree().rows();
    let tag_row = rows.iter().position(|row| row.label == "여행");
    let tag_row = DropSpot::Tree {
        tree: 0,
        row: tag_row.expect("the tag"),
    };
    let dropped = outside::items(&[at("e/9.txt")]);
    let (told, effects) = state.outside_drop(
        Some(tag_row),
        dropped,
        outside::plain(),
        outside::both(),
        false,
    );
    assert_eq!(told, None, "nothing was done with the file");
    let asked = looks_to_give(&effects);
    assert_eq!((asked.what, asked.paths), (trip(), vec![at("e/9.txt")]));
}

/// Delete takes the label off and the menu trashes the original: a drop on the trash says neither.
#[test]
fn a_row_of_a_label_is_not_dropped_on_the_trash() {
    let mut state = showing(worn(), &RED);
    let [_, bin] = crate::places::shell_places();
    let label = bin.label.clone();
    state.set_places(&[bin]);
    let rows = state.tree().rows();
    let row = rows.iter().position(|row| row.label == label);
    let spot = DropSpot::Tree {
        tree: 0,
        row: row.expect("the trash"),
    };
    state.press_row(LEFT, 0, false, false);
    let id = state.drag_id();
    let refused = Validity::FromWearing;
    assert_eq!(state.drop_hover(id, spot), Hover::Refused(refused));
}

#[test]
fn a_paste_into_a_label_gives_it() {
    let mut state = showing(worn(), &trip());
    let effects = press(&mut state, "v", CTRL).expect("a command of the window");
    let ClipboardWork::ReadFiles { token } = the_work(&effects) else {
        panic!("no read: {effects:?}");
    };
    let clipboard = files(&[at("d/x"), at("c/1.txt")], Some(DropEffect::Move), 4);

    let effects = state.clipboard_read(token, Ok(Some(clipboard)));

    // The cut stays a cut, for a folder.
    let asked = looks_to_give(&effects);
    assert_eq!(asked.paths, [at("d/x"), at("c/1.txt")]);
    // A worker found a folder and a file, and a third that is gone.
    let effects = state.looked_to_give(asked, vec![item("d/x/"), item("c/1.txt")], 1);
    let effects = done(&mut state, &effects);
    assert!(!asks_a_job(&effects), "{effects:?}");
    for path in ["d/x", "c/1.txt"] {
        let sticker = state.stickers().at(&at(path)).expect("the tag");
        assert!(sticker.wears(&trip()), "{path}");
    }
    assert_eq!(
        label_at(state.stickers(), "c/1.txt"),
        Some(Label::Red),
        "what it has besides stays"
    );
    assert_eq!(
        notices(&effects),
        ["‘여행’ 태그를 항목 2개에 붙였습니다. 1개는 없거나 붙일 수 없는 항목이라 건너뛰었습니다"]
    );
    // A paste that is to move is refused.
    assert_eq!(
        state
            .key(Command::PasteMove, NONE, Paging::rows(10), Instant::now())
            .expect("a command of the window"),
        [Effect::Notice(words::worn_moves_nothing(Said::Tags))]
    );
}

#[test]
fn nothing_is_made_in_such_a_list() {
    let mut state = showing(worn(), &RED);
    let said = |what| [Effect::Notice(words::worn_blocked(Said::Label, what))];
    let new_folder = press(&mut state, "N", CTRL_SHIFT).expect("a command");
    assert_eq!(new_folder, said(Blocked::NewFolder));
    assert_eq!(state.toggle_flat_view(LEFT), said(Blocked::FlatView));
    // With no folder chosen, or none any more, there is none to show in the system's file manager.
    for effects in [state.open_in_system_files(), state.folder_in_system_files()] {
        assert_eq!(effects, said(Blocked::SystemFiles));
    }
    assert_eq!(
        state.favorite_add(&wearing_path(&RED)),
        said(Blocked::Favorite)
    );
    // An item can have another name: it is the original that gets it.
    state.click_row(LEFT, 0, false, false);
    let effects = state.rename(LEFT);
    assert!(notices(&effects).is_empty(), "{effects:?}");
}

/// A change that another window made shows here at once: the rows that lost the label go, and those that got
/// it are looked for.
#[test]
fn a_label_given_elsewhere_shows_at_once() {
    let mut state = showing(worn(), &RED);
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).change(&items("c", &["1.txt"]), &give(Label::Blue));
    let effects = hear(&mut state, Arc::clone(&all));
    assert!(loads(&effects).is_empty(), "{effects:?}");
    assert_eq!(names(&state), ["2.txt", "3.txt"]);

    Arc::make_mut(&mut all).change(&items("f", &["6.txt"]), &give(Label::Red));
    let effects = hear(&mut state, all);
    assert_eq!(names(&state), ["2.txt", "3.txt"], "they stay meanwhile");
    answer(&mut state, effects);
    assert_eq!(names(&state), ["2.txt", "3.txt", "6.txt"]);
}

/// A worker that looked before the label was taken off brings no row back.
#[test]
fn a_late_row_of_an_item_without_the_label_does_not_come_back() {
    let mut state = showing(worn(), &RED);
    state.click_row(LEFT, 0, false, false);
    let asked = delete(&mut state);
    let _ = done(&mut state, &asked);
    let generation = state.panes()[LEFT].active_tab().generation();
    let _ = state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![rf_vfs::Change::Upsert(row(&item("c/1.txt")))],
    });
    assert_eq!(names(&state), ["2.txt", "3.txt"]);
}

#[test]
fn a_tag_renamed_takes_its_open_list_along() {
    let mut state = showing(worn(), &trip());
    state.set_places(&[drive("디스크", &temp())]);
    to_row(&mut state, "여행");
    assert_eq!(state.tree_key(TreeKey::Rename), []);
    assert!(matches!(state.modal(), Some(Modal::Name(_))));

    let asked = state.name_confirmed("Trips");
    let effects = done(&mut state, &asked);

    let new = Wears::Tag(tag("Trips"));
    assert_eq!(location(&state, LEFT), &wearing_path(&new));
    answer(&mut state, effects);
    assert_eq!(names(&state), ["3.txt"]);
    // The cursor of the keys stays on it.
    let row = state.tree_cursor_row().expect("a cursor");
    assert_eq!(state.tree().rows()[row].label, "Trips");
    // Another window that hears of it does the same.
    let mut other = showing(worn(), &trip());
    let all = Arc::clone(state.stickers());
    let _ = other.tag_follows(all, &tag("여행"), &tag("Trips"), true);
    assert_eq!(location(&other, LEFT), &wearing_path(&new));

    let effects = undo(&mut state);
    assert_eq!(location(&state, LEFT), &wearing_path(&trip()));
    answer(&mut state, effects);
    assert_eq!(names(&state), ["3.txt"]);
}

#[test]
fn a_tag_gets_the_name_of_another_only_after_a_question() {
    let mut all = worn();
    all.change(&items("c", &["1.txt", "2.txt"]), &add(&["Trips"]));
    let mut state = showing(all, &trip());
    state.set_places(&[drive("디스크", &temp())]);
    to_row(&mut state, "여행");
    state.tree_key(TreeKey::Rename);

    assert_eq!(state.name_confirmed("trips"), []);

    let Some(Modal::Confirm(question)) = state.modal() else {
        panic!("no question: {:?}", state.modal());
    };
    assert!(
        question.message.contains("Trips") && question.message.contains('2'),
        "{}",
        question.message
    );
    let asked = state.confirm_accepted();
    let effects = done(&mut state, &asked);
    let merged = Wears::Tag(tag("Trips"));
    assert_eq!(location(&state, LEFT), &wearing_path(&merged));
    answer(&mut state, effects);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt"]);
    assert_eq!(state.stickers().count(&trip()), 0);
}

#[test]
fn a_tag_taken_off_everywhere_asks_and_one_undo_brings_it_back() {
    let mut state = showing(worn(), &RED);
    state.set_places(&[drive("디스크", &temp())]);
    to_row(&mut state, "빨강");

    assert_eq!(state.tree_key(TreeKey::Remove), []);

    let Some(Modal::Confirm(question)) = state.modal() else {
        panic!("no question: {:?}", state.modal());
    };
    assert!(question.message.contains('3'), "{}", question.message);
    let asked = state.confirm_accepted();
    assert!(!asks_a_job(&asked), "{asked:?}");
    let effects = done(&mut state, &asked);
    assert_eq!(names(&state), [""; 0]);
    assert_eq!(places(&state), ["여행", "디스크"]);
    assert_eq!(notices(&effects).len(), 1);

    let effects = undo(&mut state);
    answer(&mut state, effects);
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt"]);
    assert_eq!(places(&state), ["빨강", "여행", "디스크"]);
}

#[test]
fn no_labels_no_section() {
    let mut state = with_places();
    let before = state.tree().rows().len();
    assert!(!state.has_worn());
    hear(&mut state, Arc::new(worn()));
    assert!(state.has_worn());
    assert_eq!(state.tree().rows().len(), before + 2);
    hear(&mut state, Arc::new(Stickers::default()));
    assert!(!state.has_worn());
    assert_eq!(state.tree().rows().len(), before);
}

#[test]
fn the_sidebar_shows_fifteen_tags_at_most() {
    let mut all = Stickers::default();
    all.change(&items("c", &["1"]), &give(Label::Blue));
    all.change(&items("c", &["2"]), &give(Label::Red));
    // The tag `07` is on seven items, and so on.
    for number in 1..=SIDEBAR_TAGS + 2 {
        let names: Vec<String> = (0..number).map(|at| format!("t{at}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let text = format!("{number:02}");
        all.change(&items("d", &names), &add(&[&text]));
    }
    let mut state = two_panes();
    hear(&mut state, Arc::new(all));
    state.set_places(&[drive("디스크", &temp())]);
    // The labels as they are in order, and those that are used most, by name.
    let tags: Vec<String> = (3..=SIDEBAR_TAGS + 2)
        .map(|number| format!("{number:02}"))
        .collect();
    let mut expected = vec!["빨강", "파랑"];
    expected.extend(tags.iter().map(String::as_str));
    expected.push("디스크");
    assert_eq!(places(&state), expected);
}

/// The head of the labels is a stop of the arrows, folds them with the keys, and is kept in the settings.
#[test]
fn the_keys_fold_the_labels() {
    let mut state = with_places();
    hear(&mut state, Arc::new(worn()));
    assert_eq!(places(&state), ["문서", "사진", "빨강", "여행", "디스크"]);
    to_row(&mut state, "빨강");
    state.tree_key(TreeKey::Up);
    assert_eq!(state.recent_cursor(), Some(RecentAt::Worn));
    assert_eq!(state.tree_cursor_row(), None);
    state.tree_key(TreeKey::Up);
    assert_eq!(state.tree_cursor_row(), Some(1));
    state.tree_key(TreeKey::Down);
    state.tree_key(TreeKey::Down);
    state.tree_key(TreeKey::Down);
    assert_eq!(state.tree_cursor_row(), Some(3), "여행");

    // ← goes to the head, as in a tree, and there it folds them.
    state.tree_key(TreeKey::Collapse);
    assert_eq!(state.recent_cursor(), Some(RecentAt::Worn));
    state.tree_key(TreeKey::Collapse);
    assert!(state.worn_folded());
    assert_eq!(places(&state), ["문서", "사진", "디스크"]);
    assert_eq!(state.recent_cursor(), Some(RecentAt::Worn));
    let mut settings = Settings::default();
    state.save_sidebar(&mut settings);
    assert!(settings.labels_folded);
    state.tree_key(TreeKey::Down);
    assert_eq!(state.tree_cursor_row(), Some(2), "디스크");
    state.tree_key(TreeKey::Up);
    // And ↩ opens them again.
    state.tree_key(TreeKey::Open);
    assert!(!state.worn_folded());
    assert_eq!(places(&state).len(), 5);

    // With a click while the cursor is on one of them, it goes to the head.
    to_row(&mut state, "여행");
    state.toggle_worn_fold();
    assert_eq!(state.recent_cursor(), Some(RecentAt::Worn));

    // The next run has them folded, and so does another window.
    let mut next = with_places();
    hear(&mut next, Arc::new(worn()));
    next.restore_sidebar(&settings);
    assert!(next.worn_folded());
}

/// With a recent folder there are two heads at one place: the arrows stop at both, in the order they show in.
#[test]
fn the_keys_go_through_the_recent_folders_and_the_head_of_the_labels() {
    let mut state = with_places();
    hear(&mut state, Arc::new(worn()));
    state.set_recent_folders(vec![at("r")]);
    to_row(&mut state, "빨강");
    let mut stops = Vec::new();
    for _ in 0..3 {
        state.tree_key(TreeKey::Up);
        stops.push(state.recent_cursor());
    }
    let down = [RecentAt::Head, RecentAt::Item(0), RecentAt::Worn];
    assert_eq!(stops, down.map(Some).into_iter().rev().collect::<Vec<_>>());
    state.tree_key(TreeKey::Up);
    assert_eq!(state.tree_cursor_row(), Some(1));
    for stop in down {
        state.tree_key(TreeKey::Down);
        assert_eq!(state.recent_cursor(), Some(stop));
    }
    state.tree_key(TreeKey::Down);
    assert_eq!(state.tree_cursor_row(), Some(2));
}

#[test]
fn the_keys_of_a_label_s_row_open_it_and_its_menu() {
    let mut state = with_places();
    hear(&mut state, Arc::new(worn()));
    to_row(&mut state, "빨강");
    let row = state.tree_cursor_row().expect("a cursor");
    assert_eq!(
        state.tree_key(TreeKey::Menu),
        [Effect::ShowMenu(MenuShown::Worn { row })]
    );
    let effects = state.tree_key(TreeKey::Open);
    answer(&mut state, effects);
    assert_eq!(location(&state, LEFT), &wearing_path(&RED));
    assert_eq!(names(&state), ["1.txt", "2.txt", "3.txt"]);
    // The other pane, from the menu.
    let _ = row_command(&mut state, 0, row, "open-other");
    assert_eq!(location(&state, RIGHT), &wearing_path(&RED));
    // A label has its name in the window of all seven.
    let _ = row_command(&mut state, 0, row, "rename");
    assert!(matches!(state.modal(), Some(Modal::LabelNames(_))));
}

/// It is a place as a folder is: in the history, and in the session of the next run.
#[test]
fn a_session_opens_the_list_again() {
    let mut state = showing(worn(), &RED);
    let session = state.session();
    let list = wearing_path(&RED);
    let tabs = &session.panes[LEFT].tabs;
    assert_eq!(tabs[session.panes[LEFT].active], list);

    let (left, right, home) = (folder("a"), folder("b"), folder("home"));
    let (mut next, mut effects) = AppState::restore(left, right, session, &[], Some(home));
    assert_eq!(location(&next, LEFT), &list);
    // The labels are read meanwhile.
    effects.extend(hear(&mut next, Arc::new(worn())));
    effects.retain(|effect| matches!(effect, Effect::Load(load) if load.path == list));
    let last = effects.pop().expect("it lists it");
    answer(&mut next, vec![last]);
    assert_eq!(names(&next), ["1.txt", "2.txt", "3.txt"]);

    // Back to the folder, and forward again.
    let mut go = |command| {
        let _ = state.key(command, NONE, Paging::rows(10), Instant::now());
        location(&state, LEFT).clone()
    };
    assert_eq!(go(Command::Back), folder("a"));
    assert_eq!(go(Command::Forward), list);
}

#[test]
fn an_address_of_a_label_reads_back() {
    let mut all = worn();
    all.rename_labels(vec![(Label::Red, Some("중요".to_owned()))]);
    all.change(&items("c", &["5"]), &add(&["2026/여름"]));
    let stickers = Arc::new(all);
    let mut state = two_panes();
    hear(&mut state, Arc::clone(&stickers));
    for what in [RED, trip(), Wears::Tag(tag("2026/여름"))] {
        let path = wearing_path(&what);
        for shown in [location_text(&path), place_text(&path, &stickers)] {
            let _ = state.go_to(folder("a"));
            let effects = state.enter_path(LEFT, &shown);
            assert_eq!(location(&state, LEFT), &path, "{shown}: {effects:?}");
        }
    }
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(
        place_text(&wearing_path(&RED), &stickers),
        format!("라벨{sep}중요")
    );
    // What nothing has is no list to show, and the pane stays.
    let _ = state.go_to(folder("a"));
    let effects = state.enter_path(LEFT, "태그/없음");
    assert_eq!(
        effects,
        [Effect::Notice(words::worn_by_none(Said::Tags, "없음"))]
    );
    assert_eq!(location(&state, LEFT), &folder("a"));
}

/// The list of a label has no folder of its own to be renamed, and no watcher: it is listed again when the
/// window comes to the front.
#[test]
fn the_list_is_made_again_as_the_window_comes_to_the_front() {
    let mut state = showing(worn(), &RED);
    let effects = state.window_focused();
    let list = wearing_path(&RED);
    assert!(
        loads(&effects).iter().any(|load| load.path == list),
        "{effects:?}"
    );
}

/// What a job did to an item of the list, or to the folder that it is in, has the list look again.
#[test]
fn a_job_that_touched_an_item_lists_it_again() {
    let state = showing(worn(), &RED);
    for touched in ["c/1.txt", "c"] {
        let touched = at(touched);
        assert!(state.may_wear(&RED, &[&touched].into_iter().collect()));
        assert!(!state.may_wear(&trip(), &[&touched].into_iter().collect()));
    }
    let name = OsStr::new("3.txt");
    let other = at("c").join(name.to_str().expect("text"));
    let other = other.expect("a name");
    assert!(!state.may_wear(&RED, &[&other].into_iter().collect()));
}
