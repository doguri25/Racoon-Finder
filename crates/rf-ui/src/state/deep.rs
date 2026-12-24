//! The lists of what is below a folder, from the state's side (PRD section FIND; the tab's part
//! is `pane::deep`): the flat view (하위 항목 모아 보기, FIND-06) and what the strip above such a
//! list does.
//!
//! - [`Command::FlatView`] shows everything below the active tab's folder in its list, and once
//!   more shows the folder again. Whether the folders show too, or the files of each folder below
//!   its own row, is one choice of the window ([`AppState::flat`]).
//! - While the folders are being read, 멈추기 and Esc (with nothing selected, and nothing cut)
//!   stop that, and the rows found stay ([`AppState::deep_stop`]).
//! - 위로, 뒤로 and 닫기 go to the folder itself ([`AppState::deep_close`]); 앞으로 reads the
//!   folders again.
//! - [`Command::OpenLocation`] (파일 위치 열기) opens the folder of the one item chosen in a new
//!   tab, with the item selected; the list stays in its own.
//! - A command that would make an item in the list's folder is refused with a notice
//!   ([`AppState::deep_refusal`]): the list shows many folders, and the item would be in none the
//!   user can tell. What is done to the items works as in a folder: each is at its own address
//!   ([`Tab::path_of`](crate::pane::Tab::path_of)).

use rf_core::{Attributes, Entry, Os, VPath};

use super::{AppState, Effect, load};
use crate::keys::{self, Command};
use crate::pane::{Asked, Deep, Flat};
use crate::words::{self, Blocked};

impl AppState {
    /// What `command` does in pane `side` when the pane lists what is below its folder, in the
    /// place of what it does in a folder; `None` for the folder itself, and for a command that
    /// works in such a list as anywhere.
    pub(super) fn deep_refusal(&mut self, side: usize, command: &Command) -> Option<Vec<Effect>> {
        let what = match command {
            Command::NewFolder => Blocked::NewFolder,
            Command::Paste | Command::PasteMove => Blocked::Paste,
            // Esc stops the walk before anything else but the selection it clears.
            Command::ClearSelection
                if self.tab(side).walking() && self.tab(side).selection().is_empty() =>
            {
                return Some(self.deep_stop(side));
            }
            _ => return None,
        };
        self.blocked_in_deep(side, what)
    }

    /// The notice of `what` in pane `side` when it lists what is below its folder, for a command
    /// that does not go through the keys (a menu's); `None` for the folder itself. Nothing is
    /// said under a window over the main one, or while the app ends.
    pub(super) fn blocked_in_deep(&self, side: usize, what: Blocked) -> Option<Vec<Effect>> {
        self.tab(side).deep()?;
        if self.modal.is_some() || self.quitting {
            return Some(Vec::new());
        }
        let up = keys::shortcut(&Command::Up, Os::CURRENT).unwrap_or_default();
        Some(vec![Effect::Notice(words::deep_blocked(what, &up))])
    }

    /// Ctrl+Shift+B (⇧⌘B), or the 보기 menu's 하위 항목 모아 보기: pane `side` shows everything
    /// below its folder, or the folder again when it does already. The trash, 내 PC and a collection
    /// are no folders: a notice says so.
    pub(super) fn toggle_flat_view(&mut self, side: usize) -> Vec<Effect> {
        if let Some(refused) = self
            .blocked_here(side, Blocked::FlatView)
            .or_else(|| self.blocked_in_collection(side, Blocked::FlatView))
        {
            return refused;
        }
        let flat = self.flat();
        let tab = self.tab_mut(side);
        // What a search found gives way to the flat view.
        if matches!(tab.deep().map(Deep::asked), Some(Asked::Flat(_))) {
            return load(tab.leave_deep());
        }
        vec![Effect::Load(tab.show_deep(Asked::Flat(flat)))]
    }

    /// Which rows the next flat view has. By folder, whether the folders show too says nothing: they
    /// do, over their files.
    pub fn flat(&self) -> Flat {
        if self.flat_by_folder {
            Flat::ByFolder
        } else if self.flat_with_folders {
            Flat::All
        } else {
            Flat::Files
        }
    }

    /// 폴더도 보기 in the strip of the flat view (and in the 보기 menu): the list of pane `side`
    /// shows the folders too, or no longer, and so does every flat view opened from now on: those by
    /// folder that another list may have asked for meanwhile are over.
    pub fn deep_folders(&mut self, side: usize) -> Vec<Effect> {
        self.show_flat(side, |state, flat| match flat {
            // Nothing to choose: the menu's item is off, and the strip has no such box.
            Flat::ByFolder => {}
            Flat::Files | Flat::All => {
                state.flat_by_folder = false;
                state.flat_with_folders = flat == Flat::Files;
            }
        })
    }

    /// 폴더별로 묶기 in the same places: the files of each folder below its own row, or no longer.
    pub fn deep_by_folder(&mut self, side: usize) -> Vec<Effect> {
        self.show_flat(side, |state, flat| {
            state.flat_by_folder = flat != Flat::ByFolder;
        })
    }

    /// The next flat view has the rows `flat`, as the settings keep it. Those that show stay as they are.
    pub fn set_flat(&mut self, flat: Flat) {
        self.flat_by_folder = flat == Flat::ByFolder;
        if !self.flat_by_folder {
            self.flat_with_folders = flat == Flat::All;
        }
    }

    /// Shows the flat view of pane `side` as `choose` has it after it was told how it is.
    fn show_flat(&mut self, side: usize, choose: impl FnOnce(&mut AppState, Flat)) -> Vec<Effect> {
        if !self.deep_can(side) {
            return Vec::new();
        }
        let Some(&Asked::Flat(was)) = self.tab(side).deep().map(Deep::asked) else {
            return Vec::new();
        };
        choose(self, was);
        let flat = self.flat();
        if flat == was {
            return Vec::new();
        }
        vec![Effect::Load(
            self.tab_mut(side).show_deep(Asked::Flat(flat)),
        )]
    }

    /// 멈추기 (and Esc): the walk of pane `side`'s list stops where it is, and the rows it found
    /// stay. What jobs touched meanwhile is looked at again now.
    pub fn deep_stop(&mut self, side: usize) -> Vec<Effect> {
        if !self.deep_can(side) {
            return Vec::new();
        }
        let tab = self.tab_mut(side);
        let old = tab.generation();
        if !tab.stop_walk() {
            return Vec::new();
        }
        let left = tab.recheck_left();
        let generation = tab.generation();
        self.relisted(old, generation);
        left.map(Effect::Recheck).into_iter().collect()
    }

    /// 닫기 of the strip: pane `side` shows its folder itself.
    pub fn deep_close(&mut self, side: usize) -> Vec<Effect> {
        if !self.deep_can(side) {
            return Vec::new();
        }
        load(self.tab_mut(side).leave_deep())
    }

    /// Gives pane `side` the keys for a button of its strip; `false` where the strip does
    /// nothing: under a window over the main one, and while the app ends.
    pub(super) fn deep_can(&mut self, side: usize) -> bool {
        if self.modal.is_some() || self.quitting {
            return false;
        }
        self.activate(side);
        true
    }

    /// Ctrl+Enter (⌘↩), or 파일 위치 열기 in the item menu of a list of what is below a folder, and of
    /// a collection: the folder the one item chosen in pane `side` is in opens in a new tab, with the item
    /// selected, and the list stays in its tab. A hidden item that a search was asked for shows
    /// in no folder while hidden items do not: a notice says so. Nothing in a folder's own list,
    /// whose folder shows already, and nothing for several items.
    pub(super) fn open_location(&mut self, side: usize) -> Vec<Effect> {
        if !self.tab(side).gathers() {
            return Vec::new();
        }
        let chosen = self.chosen_entries(side);
        let [(path, entry)] = chosen.as_slice() else {
            return Vec::new();
        };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Vec::new();
        };
        let name = name.to_os_string();
        let notice = (!self.tab(side).filter().is_visible(entry)).then(|| {
            let shown = name.to_string_lossy();
            let key = keys::shortcut(&Command::ToggleHidden, Os::CURRENT).unwrap_or_default();
            let protected = entry.attributes.contains(Attributes::SYSTEM);
            Effect::Notice(words::location_hidden(&shown, protected, &key))
        });
        let request = self.panes[side].add_tab(folder);
        self.tab_mut(side).select_names(&[name]);
        std::iter::once(Effect::Load(request))
            .chain(notice)
            .collect()
    }
}

/// The folder every one of `items` is in; `None` for items of several folders, and for none.
pub(super) fn common_folder(items: &[(VPath, &Entry)]) -> Option<VPath> {
    let folder = items.first()?.0.parent()?;
    items
        .iter()
        .all(|(path, _)| path.parent().as_ref() == Some(&folder))
        .then_some(folder)
}
