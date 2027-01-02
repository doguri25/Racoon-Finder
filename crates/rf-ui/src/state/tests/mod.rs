//! Tests of [`AppState`](super::AppState): the panes, the keys and the tree ([`nav`]), the
//! file commands, the jobs and the dialogs ([`jobs`]), dragging rows ([`drag`]) and out of the
//! window ([`drag_out`]), and the layout and the commands between the panes ([`layout`]), the
//! tree from the keyboard ([`sidebar`]),
//! the tabs ([`tabs`]), the selection tools and listing again ([`select`]), what windows beside
//! each other give and take ([`beside`]) and a drag of rows between them ([`between_windows`]),
//! the system clipboard
//! ([`clipboard`]), the properties window ([`properties`]), the item menu and the system's ways
//! to open an item ([`shell`]), the folder tree's modes and the toolbar ([`trees`]), with the
//! helpers they share.

use super::*;
use crate::keys;
use crate::places::PlaceKind;
use rf_core::{Attributes, Entry, EntryKind, ErrorKind, Os};
use rf_jobs::{JobId, JobReport};
use rf_vfs::SortOrder;
use slint::platform::Key;
use std::sync::Arc;

mod address;
mod ai;
mod archive;
mod batch;
mod beside;
mod between_windows;
mod clipboard;
mod collection_menus;
mod collections;
mod compare;
mod compose;
mod convert;
mod convert_button;
mod copies;
mod deep;
mod disks;
mod drag;
mod drag_out;
mod drop_rule;
mod dups;
mod eject;
mod favorites;
mod follow;
mod jobs;
mod layout;
mod links;
mod list_menus;
mod long_press;
mod make_folders;
mod measure;
mod menu;
mod nav;
mod outside;
mod pack;
mod pane_menus;
mod panel;
mod pdf_viewer;
mod photo;
mod pick;
mod playing;
mod pointer;
mod preview;
mod properties;
mod removal;
mod report;
mod requests;
mod search;
mod select;
mod session;
mod shell;
mod show_photos;
mod show_text;
mod sidebar;
mod sidebar_menus;
mod sought;
mod stickers;
mod tabs;
mod tagging;
mod text_viewer;
mod trash;
mod tray;
mod trees;
mod undo_list;
mod unpack;
mod update;
mod usage;
mod view;
mod viewer;
mod wearing;
mod windows;
mod worn;

fn folder(name: &str) -> VPath {
    VPath::local(std::env::temp_dir().join(name)).expect("a local path")
}

fn file(name: &str) -> Entry {
    Entry::new(name, EntryKind::File)
}

fn dir(name: &str) -> Entry {
    Entry::new(name, EntryKind::Dir)
}

fn loads(effects: &[Effect]) -> Vec<&LoadRequest> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Load(request) => Some(request),
            _ => None,
        })
        .collect()
}

/// The one request among `effects`.
fn the_load(effects: &[Effect]) -> LoadRequest {
    match loads(effects).as_slice() {
        [request] => (*request).clone(),
        other => panic!("expected one load, got {other:?} in {effects:?}"),
    }
}

/// `effects` without the read of the free space that the end of every job asks for (a test
/// of its own looks at that).
fn without_space_reads(effects: Vec<Effect>) -> Vec<Effect> {
    effects
        .into_iter()
        .filter(|effect| !matches!(effect, Effect::ReadSpace { .. }))
        .collect()
}

/// A window state whose left pane at `a` lists `left` and whose right pane at `b` lists
/// `right`.
fn ready(left: Vec<Entry>, right: Vec<Entry>) -> AppState {
    let (mut state, effects) = AppState::new(folder("a"), folder("b"), Some(folder("home")));
    let requests = loads(&effects);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, folder("a"));
    assert_eq!(requests[1].path, folder("b"));
    for (request, entries) in requests.into_iter().zip([left, right]) {
        let generation = request.generation;
        let effects = state.loaded(LoadEvent::Listed {
            generation,
            entries,
        });
        assert_eq!(effects, []);
    }
    state
}

fn rows(state: &AppState, side: usize) -> Vec<&str> {
    state.panes()[side]
        .active_tab()
        .visible()
        .iter()
        .map(|entry| entry.name.to_str().expect("test names are text"))
        .collect()
}

fn selected(state: &AppState, side: usize) -> Vec<usize> {
    let tab = state.panes()[side].active_tab();
    tab.selection().indices(tab.visible())
}

fn cursor(state: &AppState, side: usize) -> Option<usize> {
    state.panes()[side].active_tab().selection().cursor()
}

fn press(state: &mut AppState, text: &str, mods: Mods) -> Option<Vec<Effect>> {
    let command = keys::command_for(text, mods, Os::Windows).expect("a shortcut");
    state.key(command, mods, Paging::rows(10), Instant::now())
}

/// The item `name` of the menu that opens for row `row` of tree `tree` now.
fn row_command(state: &mut AppState, tree: usize, row: usize, name: &str) -> Vec<Effect> {
    let row = state.side_row(tree, row);
    row.map_or_else(Vec::new, |row| state.side_row_command(tree, &row, name))
}

fn special(key: Key) -> String {
    char::from(key).to_string()
}

const NONE: Mods = Mods::NONE;

const SHIFT: Mods = Mods {
    shift: true,
    ..NONE
};

const CTRL: Mods = Mods { ctrl: true, ..NONE };

const ALT: Mods = Mods { alt: true, ..NONE };

const CTRL_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    ..NONE
};
