//! Dragging rows into another folder (DND, PRD 5.4): a press on a row of a pane readies a drag
//! of the items it would carry, the window asks while the drag hovers whether a place takes
//! them, and a drop there submits their move or copy at once, without the picker. A child of
//! [`state`](super), so these methods see the fields of [`AppState`].
//!
//! What a drop does is the state's to choose, not the window's (DND-02): the modifier keys held
//! ([`AppState::modifiers_changed`], which the window tells as they change), the setting of
//! 보기 ▸ 설정 ([`AppState::set_drag_default`]) and the drives of the sidebar (for the system's
//! way: a move within a drive, a copy to another) go into [`drop_rule::choose`], at every hover
//! and at the drop. The choice of 놓을 때 묻기 drops nothing yet: the menu shows where the drop
//! was, and the transfer it chooses goes the way a drop's would ([`AppState::drop_menu_chosen`],
//! [`AppState::drop_menu_link`]). The keys for a link make links instead (OPS-08, module
//! `links`).
//!
//! The items are noted when the press readies the drag ([`Drag`]), under an id that the
//! drag's payload carries ([`AppState::drag_id`]): a drop always moves the items the drag
//! started with, even when the pane's rows have changed since (a folder's watch), and a payload
//! of another drag takes nothing. Whether a place takes them is found from the paths alone, as
//! the picker finds before a worker has looked ([`validate`] without facts): never one of the
//! items or a folder inside one, nor the folder they are in, for a copy too (DND-09: a drop
//! back where they are does nothing). A hover asks at every move of the pointer, so each
//! folder's answer is kept for the drag. The job checks the rest (room, rights) and asks about
//! a name that is taken ([`ConflictPolicy::Ask`]).
//!
//! A press on a row that is selected leaves the selection as it is, so that the drag that may
//! follow carries all of it; the release, when no drag came of the press, then does what the
//! click does ([`AppState::release_row`]). A press on a row that is not selected is the click
//! at once.
//!
//! A drag that rests on a place that takes it for [`SPRING_DELAY`] opens it (DND-08,
//! [`AppState::drag_rests`]): the controller's timer counts the rest, and the drag goes on. A
//! move a drop submits is noted with how many items it carries (`AppState::drop_transfer`),
//! so that its end offers its undo for [`MOVE_TOAST_TIME`] (DND-07, module `jobs`).
//!
//! A drag that leaves the window goes on as the system's drag to other apps (DND-05 보내기,
//! [`AppState::drag_leaves_window`]), once, with the local paths of its items and its id; it
//! stays readied, so that it is still this drag of rows should it come back over the window
//! (module `outside`). Its end ([`AppState::drag_out_ended`]) makes no job, whatever the app that
//! took it did: that app finishes a move, and the app deletes nothing.
//!
//! The app's other windows know that drag too (DND-01, 창↔창): while it is in flight, the window
//! it left tells them what it carries ([`AppState::flight`], kept by `crate::windows`), and a
//! window it comes over takes it as a drag of rows from another window of the app
//! ([`AppState::drag_in_flight`], [`DropSource::ThisApp`]), by the rule between panes. No window
//! reads another's state for it: the record is an owned copy, which the other windows only read.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rf_core::{EntryKind, Os, VPath};
use rf_jobs::{ConflictPolicy, JobSpec, TransferMode, TransferOptions, TransferSpec};
use rf_platform::dnd::{DragMods, DropEffect, Effects};
use rf_platform::drop_kind;

use super::convert::NoConvert;
use super::drop_rule::{self, DropChoice};
use super::favorites::Unkept;
use super::jobs::submit;
use super::links::link_job;
use super::windows::WindowId;
use super::{AppState, Collecting, Effect, MenuShown, ToGive, load};
use crate::gathered::{Gathered, gathered_at, is_gathered, wears_at};
use crate::jobs::JobEffect;
use crate::pane::{Pane, next_generation};
use crate::pick::{PickRequest, Validity, moving, validate};
use crate::places::PlaceKind;
use crate::settings::DragDefault;
use crate::stickers::Wears;
use crate::words;

/// How long a drag rests on a place before the place opens ([`AppState::drag_rests`]).
pub const SPRING_DELAY: Duration = Duration::from_millis(1000);

/// How long the toast that offers to undo a dragged move shows (DND-07).
pub const MOVE_TOAST_TIME: Duration = Duration::from_secs(5);

/// The items a drag from a pane carries, as they were when the press readied it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drag {
    /// What the drag's payload carries ([`AppState::drag_id`]): one counter of the process gives
    /// it, so no two drags of the app's windows ever have the same id, and the system's drag of
    /// one window's rows names that drag alone in every window ([`Flight`]).
    pub id: u64,
    /// The pane the rows are dragged from.
    pub side: usize,
    /// The items and the folder they are in, as a move: [`validate`] then refuses that folder
    /// too, which a drop of either kind does not take.
    pub request: PickRequest,
    /// Why the 휴지통 of the sidebar does not take the rows, as those of a collection.
    no_trash: Option<Validity>,
    /// What each folder hovered so far makes of the items ([`validate`] without facts).
    takes: HashMap<VPath, Validity>,
    /// What the button of 바꾸기 makes of them; `None` before the drag was over it.
    pub(super) converts: Option<Result<(), NoConvert>>,
    /// The folder the last hover showed the items would go into; `None` after a hover where
    /// nothing takes them.
    pub(super) shown: Option<VPath>,
    /// The drag went on out of the window as the system's drag
    /// ([`AppState::drag_leaves_window`]).
    out: bool,
    /// The notice said that its items do not leave the window ([`AppState::drag_stays`]).
    told: bool,
}

/// A drag of rows that goes on out of the window as the system's drag (DND-05 보내기,
/// [`AppState::drag_leaves_window`]): the local paths of its items, which the system carries to
/// another app, and the drag's id, which the system's drag carries along, so that the window's
/// own drop target knows the drag should it come back over the window
/// ([`DroppedItems::ours`](rf_platform::dnd::DroppedItems::ours)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragOut {
    pub paths: Vec<PathBuf>,
    pub ours: u64,
}

/// The record of a drag of rows that a window of the app carries out as the system's drag
/// ([`AppState::flight`]), which that window leaves for the app's other windows while the drag
/// is in flight: from its start until the system tells its end. A window the system's drag
/// comes over finds in it what the drop needs ([`AppState::drag_in_flight`]), without a call
/// into the window the rows came from, which may be inside the system's loop of that drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flight {
    /// The window the rows are dragged from.
    pub window: WindowId,
    /// The drag's id, which the system's drag carries ([`DragOut::ours`]).
    pub id: u64,
    /// The items of the press that readied the drag, and the folder they are in.
    pub request: PickRequest,
    /// Why the 휴지통 of the sidebar does not take the rows.
    pub no_trash: Option<Validity>,
}

/// Whose drag of the system's is over the window ([`AppState::drop_source`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropSource {
    /// This window's own drag of rows, which went out of the window and came back.
    ThisWindow,
    /// A drag of rows from `window`, another window of the app: a drop takes it as a drag between
    /// panes (DND-01).
    ThisApp { window: WindowId },
    /// Another app's drag, or another running copy of this app's (DND-05 받기).
    Other,
}

/// A drag of rows from another window of the app over this one, as its [`Flight`] tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BesideDrag {
    window: WindowId,
    /// The items of its press, under its id, with what each folder hovered here makes of them.
    /// Its `side` names no pane of this window: a drop goes by the pane it lands on.
    drag: Drag,
}

/// A place a drag is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropSpot {
    /// Row `row` of the list of pane `side`, or the list below its rows (`None`). The row of a
    /// folder takes the items into that folder; any other row, and the list below them, into
    /// the folder the pane shows.
    Pane { side: usize, row: Option<usize> },
    /// Tab `index` of pane `side`: into its folder.
    Tab { side: usize, index: usize },
    /// Row `row` of folder tree `tree` (0 the shared one or the left pane's, 1 the right
    /// pane's): into its folder.
    Tree { tree: usize, row: usize },
    /// The list of favorites, between its items: the gap `index` (before favorite `index`;
    /// `None`: after the last one, which is also where the empty part of the list drops). A drop
    /// there keeps the folders as favorites and moves nothing (DND-01); a favorite dragged
    /// within the list is moved there.
    Favorites { index: Option<usize> },
    /// The button of 바꾸기 in the toolbar: the files become others, of a kind that its menu asks for, and
    /// nothing is moved (module `convert`).
    Convert,
}

/// What a place a drag is over would do with the items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropOffer {
    /// The folder they would go into.
    pub folder: VPath,
    /// What a drop there does, with the keys held now.
    pub choice: DropChoice,
}

/// A drop that waits for the menu of 놓을 때 묻기: the items the drag carried, the folder they
/// go into, the pane they came from (or that took them, for a drag of another app), and what
/// the drag allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AskedDrop {
    pub(super) sources: Vec<VPath>,
    pub(super) folder: VPath,
    pub(super) side: usize,
    pub(super) allowed: Effects,
    /// It is one item, which is a folder (for a drag of another app: by its name).
    pub(super) one_is_dir: bool,
}

impl AskedDrop {
    /// Whether the menu offers 압축해서 넣기: an archive is made of copies, of files on a disk, and
    /// goes into a folder there.
    pub(super) fn can_pack(&self) -> bool {
        self.allowed.contains(DropEffect::Copy)
            && self.folder.as_local().is_some()
            && self.sources.iter().all(|path| path.as_local().is_some())
    }
}

/// What a place a drag hovers over makes of it, for the window to show beside the pointer
/// (DND-03) and around the place, and for a rest there (DND-08): the same for a drag of rows and
/// for a drag of another app (module `outside`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hover {
    /// The place takes the items: a drop there does what the offer says, which is nothing for
    /// keys that ask for what the drag does not allow.
    Takes(DropOffer),
    /// The place does not take them, for this reason.
    Refused(Validity),
    /// The drag of another app carries paths, none of which is one to take (a device's, a
    /// relative one).
    NoPaths,
    /// The gap `index` of the list of favorites (`None`: its end) takes the `count` folders as
    /// favorites: a drop there adds them and moves nothing.
    Keeps { index: Option<usize>, count: usize },
    /// The list of favorites does not take the drag, for this reason.
    NoKeep(Unkept),
    /// The collection `name` takes the items (FIND-07): a drop there puts them in it, whatever the
    /// keys, and moves nothing.
    Collects { name: String },
    /// The label or the tag `what`, which is called `name`, takes the items: a drop there gives it to them,
    /// whatever the keys, and moves nothing.
    Gives { what: Wears, name: String },
    /// The button of 바꾸기 takes the files: a drop there asks what they are made into, whatever the keys,
    /// and moves nothing.
    Converts,
    /// The button does not take them, for this reason.
    NoConvert(NoConvert),
    /// Nothing here takes drops; or the drag is none the window knows, or a window shows over
    /// the main one.
    Nothing,
}

impl Hover {
    /// What a drop there would do, for the pointer of a drag that `allowed` these: `None` where it
    /// does nothing. The menu of 놓을 때 묻기 shows as a move where the drag allows one, else as a
    /// copy, else as a link.
    pub fn effect(&self, allowed: Effects) -> Option<DropEffect> {
        // New files are made of them: the nearest the system has is a copy. A move shows only where the
        // drag allows nothing else (⌘ held over a file of Finder); the drop says that nothing was done.
        if *self == Hover::Converts {
            return [DropEffect::Copy, DropEffect::Link, DropEffect::Move]
                .into_iter()
                .find(|effect| allowed.contains(*effect));
        }
        let Hover::Takes(offer) = self else {
            // An addition to the favorites or to a collection, and a label, show as a link where the
            // drag allows one (File Explorer's "pin"), else as a copy: never as a move, which the other
            // app would finish by deleting what it dragged.
            if !matches!(
                self,
                Hover::Keeps { .. } | Hover::Collects { .. } | Hover::Gives { .. }
            ) {
                return None;
            }
            return [DropEffect::Link, DropEffect::Copy]
                .into_iter()
                .find(|effect| allowed.contains(*effect));
        };
        match offer.choice {
            DropChoice::Do(effect) => Some(effect),
            DropChoice::Ask if allowed.contains(DropEffect::Move) => Some(DropEffect::Move),
            DropChoice::Ask if allowed.contains(DropEffect::Copy) => Some(DropEffect::Copy),
            DropChoice::Ask => Some(DropEffect::Link),
            DropChoice::Refuse(_) => None,
        }
    }
}

/// What the effects of a drop did: the mode of the transfer they submit, a link they make, or
/// `None` (a notice, the menu of 놓을 때 묻기, nothing).
pub fn dropped_effect(effects: &[Effect]) -> Option<DropEffect> {
    effects.iter().find_map(|effect| match effect {
        Effect::Job(JobEffect::Submit {
            spec: JobSpec::Transfer(transfer),
            ..
        }) => Some(match transfer.mode {
            TransferMode::Copy => DropEffect::Copy,
            TransferMode::Move => DropEffect::Move,
        }),
        Effect::Job(JobEffect::Submit {
            spec: JobSpec::MakeLink { .. },
            ..
        }) => Some(DropEffect::Link),
        _ => None,
    })
}

/// What a drop with the right button, or another drop that asks whatever the keys, does where
/// the drag `allowed` these: the menu of 놓을 때 묻기, where a copy or a move is allowed.
pub(super) fn asked(allowed: Effects) -> DropChoice {
    drop_rule::choose(
        Os::CURRENT,
        DragDefault::Ask,
        DragMods::default(),
        allowed,
        || false,
    )
}

/// The menu of 놓을 때 묻기 for the drop `asked`: it offers only what the drag
/// allows (a drag of another app on Linux allows no move, and its menu no 여기로 이동; one that
/// allows no link has no 여기에 링크 만들기).
pub(super) fn ask_menu(asked: &AskedDrop) -> Effect {
    let allowed = asked.allowed;
    Effect::ShowMenu(MenuShown::AskDrop {
        moves: allowed.contains(DropEffect::Move),
        copies: allowed.contains(DropEffect::Copy),
        links: allowed.contains(DropEffect::Link),
        packs: asked.can_pack(),
    })
}

/// A press on a selected row, whose click waits for the release: no drag came of it then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingClick {
    side: usize,
    /// The row's item, which the click finds by its name: rows may come and go meanwhile.
    name: OsString,
    ctrl: bool,
}

/// What a drag that `allowed` these can do with items of `from` (`None`: of another app) in
/// `folder`: no link leads to an item of an archive, and none is made in one.
pub(super) fn allowed_at(from: Option<&VPath>, folder: &VPath, allowed: Effects) -> Effects {
    let is_inside = |place: &VPath| place.holder().is_some();
    if is_inside(folder) || from.is_some_and(is_inside) {
        allowed.without(Effects::LINK)
    } else {
        allowed
    }
}

impl AppState {
    /// A left press on row `row` of pane `side`, with Ctrl or Shift held: the pane gets the
    /// keyboard and the row the cursor. On a row that is not selected, or with Shift, it is
    /// the click ([`AppState::click_row`]) at once; on a selected row the selection stays,
    /// for a drag of all of it, and the click waits for [`AppState::release_row`]. Either way
    /// the press readies a drag of the items that are then selected, but in a list of the shell
    /// (휴지통, 내 PC), whose rows are no items to drag.
    pub fn press_row(&mut self, side: usize, row: usize, ctrl: bool, shift: bool) -> Vec<Effect> {
        self.activate(side);
        self.pending_click = None;
        // A press after a Tab of the name window: the next rename does not open over it.
        self.rename_walk = None;
        // A drop that waited for the menu of 놓을 때 묻기 is not made after another drag starts,
        // and no drag of another app is over the window while the button is down in it.
        self.asked_drop = None;
        self.asked_convert = None;
        self.outside = None;
        self.beside_drag = None;
        // A row the window drew and the state no longer has readies no drag, rather than
        // leaving the last press's.
        self.drag = None;
        let id = self.tab(side).id();
        let (selection, rows) = self.tab_mut(side).selection_mut();
        let Some(entry) = rows.get(row) else {
            self.pressed = [None, None];
            return Vec::new();
        };
        let pressed = Some((id, entry.name.clone()));
        let effects = if selection.is_selected(&entry.name) && !shift {
            let name = entry.name.clone();
            selection.set_cursor(row, rows);
            self.pending_click = Some(PendingClick { side, name, ctrl });
            Vec::new()
        } else {
            self.click_row(side, row, ctrl, shift)
        };
        self.pressed = [self.pressed[1].take(), pressed];
        // The rows of a list of the shell (the trash's items, the drives) go nowhere by a drag:
        // the trash's come out with 복원 or 위치를 골라 꺼내기….
        let no_trash = match gathered_at(self.tab(side).location()) {
            Some(Gathered::Collection(_)) => Some(Validity::FromCollection),
            Some(Gathered::Wears(_)) => Some(Validity::FromWearing),
            None => None,
        };
        self.drag = self
            .pick_request(side, TransferMode::Move)
            .filter(|request| crate::tree::holds_folders(&request.from_dir))
            .map(|request| Drag {
                id: next_generation(),
                side,
                request,
                no_trash,
                takes: HashMap::new(),
                converts: None,
                shown: None,
                out: false,
                told: false,
            });
        effects
    }

    /// A double click on row `row` of pane `side`: the item both its presses were on opens
    /// ([`AppState::open_row`]). Rows can come and go between them, while folders are searched
    /// above all, and bring another item under the pointer: then nothing opens.
    pub fn open_pressed(&mut self, side: usize, row: usize) -> Vec<Effect> {
        let [first, second] = std::mem::take(&mut self.pressed);
        let Some((tab, name)) = second else {
            return self.open_row(side, row);
        };
        let one_item = first.is_none_or(|first| first == (tab, name.clone()));
        if !one_item || self.tab(side).id() != tab {
            return Vec::new();
        }
        let rows = self.tab(side).visible();
        // It may have moved since the second press.
        let there = |row: &usize| rows.get(*row).is_some_and(|entry| entry.name == name);
        match Some(row)
            .filter(there)
            .or_else(|| rows.iter().position(|entry| entry.name == name))
        {
            Some(row) => self.open_row(side, row),
            None => Vec::new(),
        }
    }

    /// The release of a press on row `row` of pane `side` that no drag came of: the click a
    /// press on a selected row left waiting is done now (the row alone is selected, or with
    /// Ctrl it is no longer selected).
    pub fn release_row(&mut self, side: usize, row: usize) -> Vec<Effect> {
        let Some(pending) = self.pending_click.take() else {
            return Vec::new();
        };
        let tab = self.tab(side);
        let pressed = tab
            .visible()
            .iter()
            .position(|entry| entry.name == pending.name);
        if pending.side != side || pressed != Some(row) {
            return Vec::new();
        }
        self.click_row(side, row, pending.ctrl, false)
    }

    /// The id the payload of a drag from the panes carries now: that of the drag the last
    /// press readied, or 0, which no drag has.
    pub fn drag_id(&self) -> u64 {
        self.drag.as_ref().map_or(0, |drag| drag.id)
    }

    /// The drag readied by the last press, if any.
    pub fn drag(&self) -> Option<&Drag> {
        self.drag.as_ref()
    }

    /// The drag whose payload carries `id`: the one the last press readied, else the drag of rows
    /// from another window of the app over this one ([`AppState::drag_in_flight`]). Never for 0,
    /// which no drag has.
    pub(super) fn drag_mut(&mut self, id: u64) -> Option<&mut Drag> {
        if id == 0 {
            return None;
        }
        if self.drag.as_ref().is_some_and(|drag| drag.id == id) {
            return self.drag.as_mut();
        }
        self.beside_drag
            .as_mut()
            .map(|beside| &mut beside.drag)
            .filter(|drag| drag.id == id)
    }

    /// [`AppState::drag_mut`], to look at.
    pub(super) fn drag_ref(&self, id: u64) -> Option<&Drag> {
        if id == 0 {
            return None;
        }
        self.drag.as_ref().filter(|drag| drag.id == id).or_else(|| {
            self.beside_drag
                .as_ref()
                .map(|beside| &beside.drag)
                .filter(|drag| drag.id == id)
        })
    }

    /// Takes the drag whose payload carries `id` ([`AppState::drag_mut`]) for its drop, and says
    /// whether it is another window's: a drop of that one goes by the pane it lands on, and
    /// leaves this window's own press as it is.
    pub(super) fn take_drag(&mut self, id: u64) -> Option<(Drag, bool)> {
        if id == 0 {
            return None;
        }
        if let Some(drag) = self.drag.take_if(|drag| drag.id == id) {
            self.pending_click = None;
            return Some((drag, false));
        }
        self.beside_drag
            .take_if(|beside| beside.drag.id == id)
            .map(|beside| (beside.drag, true))
    }

    /// Whose drag of the system's carries the id `ours` ([`DroppedItems::ours`]): this window's
    /// drag of rows, gone out and come back; another window's of the app, whose record of the
    /// drag in flight the window was told ([`AppState::drag_in_flight`]); or another app's (no id,
    /// or the id of no drag the window knows: another running copy of the app tags its drags
    /// with another process).
    ///
    /// [`DroppedItems::ours`]: rf_platform::dnd::DroppedItems::ours
    pub fn drop_source(&self, ours: Option<u64>) -> DropSource {
        let Some(id) = ours.filter(|&id| id != 0) else {
            return DropSource::Other;
        };
        if self.drag_id() == id {
            return DropSource::ThisWindow;
        }
        match &self.beside_drag {
            Some(beside) if beside.drag.id == id => DropSource::ThisApp {
                window: beside.window,
            },
            _ => DropSource::Other,
        }
    }

    /// The archives that take changes are `known` now: what the folders hovered so far make of the
    /// drags is asked again.
    pub(super) fn drags_know(&mut self, known: &HashSet<VPath>) {
        let beside = self.beside_drag.as_mut().map(|beside| &mut beside.drag);
        for drag in self.drag.iter_mut().chain(beside) {
            drag.request.archives = Some(known.clone());
            drag.takes.clear();
        }
    }

    /// The record of the drag of rows that went out of the window as the system's drag
    /// ([`AppState::drag_leaves_window`]) and is not over yet, as the window `window` (this one)
    /// leaves it for the app's other windows ([`Flight`]); `None` for no drag readied, and for one
    /// that never went out.
    pub fn flight(&self, window: WindowId) -> Option<Flight> {
        let drag = self.drag.as_ref().filter(|drag| drag.out)?;
        Some(Flight {
            window,
            id: drag.id,
            request: drag.request.clone(),
            no_trash: drag.no_trash,
        })
    }

    /// The system tells of a drag over the window, and `flight` is the record of the drag of rows
    /// that another window of the app carries out, when the system's drag is that one (`None`:
    /// it is not). From then on the drag of the system that carries its id is a drag of rows from
    /// that window ([`DropSource::ThisApp`]): it hovers and drops by the rule between panes, with
    /// the items of its press ([`AppState::outside_hover`], [`AppState::outside_drop`]). Told again
    /// at each step of the drag: the same drag keeps what the folders hovered so far make of it,
    /// and its items are copied only once, when it is new to the window.
    pub fn drag_in_flight(&mut self, flight: Option<&Flight>) {
        let Some(flight) = flight else {
            self.beside_drag = None;
            return;
        };
        if self
            .beside_drag
            .as_ref()
            .is_some_and(|beside| beside.window == flight.window && beside.drag.id == flight.id)
        {
            return;
        }
        // The folders it passes over here are of the archives this window knows.
        let mut request = flight.request.clone();
        request.archives = Some(self.changeable().clone());
        self.beside_drag = Some(BesideDrag {
            window: flight.window,
            drag: Drag {
                id: flight.id,
                side: self.active,
                request,
                no_trash: flight.no_trash,
                takes: HashMap::new(),
                converts: None,
                shown: None,
                out: true,
                told: false,
            },
        });
    }

    /// Whether Shift is held, as the window last heard.
    pub fn shift_held(&self) -> bool {
        self.drag_mods.shift
    }

    /// The modifier keys held now, as the window tells them at each change: the next hover and
    /// the next drop choose with them.
    pub fn modifiers_changed(&mut self, mods: DragMods) {
        self.drag_mods = mods;
    }

    /// What a drop does without a modifier key (보기 ▸ 설정 ▸ 끌어 놓기).
    pub fn drag_default(&self) -> DragDefault {
        self.drag_default
    }

    pub fn set_drag_default(&mut self, default: DragDefault) {
        self.drag_default = default;
    }

    /// Whether a move made by a drag offers its undo once it is done (보기 ▸ 설정, DND-07).
    pub fn move_undo_toast(&self) -> bool {
        self.move_undo_toast
    }

    pub fn set_move_undo_toast(&mut self, on: bool) {
        self.move_undo_toast = on;
    }

    /// Whether the place `spot` takes the items of the drag whose payload carries `id`, into
    /// which folder, and what a drop there does with the keys held now: never while a window
    /// shows over the main window or the app ends, nor for the payload of another drag. Found
    /// from the paths alone, so that it can answer at every move of the pointer. The drag notes
    /// the folder, which the window shows, unless the keys refuse the drop there.
    pub fn drop_offer(&mut self, id: u64, spot: DropSpot) -> Option<DropOffer> {
        self.offer_with(id, spot, self.drag_mods, Effects::ALL)
    }

    /// What the place `spot` makes of the drag readied last, whose payload carries `id`, for the
    /// window to show ([`AppState::drop_offer`], else [`AppState::drop_refused`]).
    pub fn drop_hover(&mut self, id: u64, spot: DropSpot) -> Hover {
        self.hover_with(id, spot, self.drag_mods, Effects::ALL)
    }

    /// [`AppState::drop_hover`] with the keys `mods` and a drag that `allowed` these: a drag of
    /// rows that went out of the window and came back through the system's drag tells its own
    /// (module `outside`).
    pub(super) fn hover_with(
        &mut self,
        id: u64,
        spot: DropSpot,
        mods: DragMods,
        allowed: Effects,
    ) -> Hover {
        if let DropSpot::Favorites { index } = spot {
            return self.keep_hover_rows(id, index, mods);
        }
        if spot == DropSpot::Convert {
            return self.convert_hover_rows(id);
        }
        if let Some(list) = self.gathered_spot(spot) {
            let Some(drag) = self.drag_ref(id) else {
                return Hover::Nothing;
            };
            let hover = self.gather_hover(&list, &drag.request.sources);
            let takes = matches!(hover, Hover::Collects { .. } | Hover::Gives { .. });
            let shown = takes.then_some(list);
            if let Some(drag) = self.drag_mut(id) {
                drag.shown = shown;
            }
            return hover;
        }
        match self.offer_with(id, spot, mods, allowed) {
            Some(offer) => Hover::Takes(offer),
            None => self
                .drop_refused(id, spot)
                .map_or(Hover::Nothing, Hover::Refused),
        }
    }

    /// [`AppState::drop_offer`] with the keys `mods` and a drag that `allowed` these: a drag of
    /// rows that went out of the window and came back through the system's drag tells its own
    /// (module `outside`).
    pub(super) fn offer_with(
        &mut self,
        id: u64,
        spot: DropSpot,
        mods: DragMods,
        allowed: Effects,
    ) -> Option<DropOffer> {
        if self.modal.is_some() || self.quitting {
            return None;
        }
        let folder = self.spot_folder(spot).filter(|_| !self.deep_list_at(spot));
        let to_trash = self.trash_spot(spot);
        let drag = self.drag_mut(id)?;
        drag.shown = None;
        let folder = folder?;
        // The 휴지통 of the sidebar takes the items into the trash, as Delete does; those of an
        // archive stay in it, and Delete does something else in a collection and in the list of a label.
        if to_trash {
            if drag.request.from_dir.holder().is_some() || drag.no_trash.is_some() {
                return None;
            }
            drag.shown = Some(folder.clone());
            return Some(DropOffer {
                folder,
                choice: DropChoice::Do(DropEffect::Move),
            });
        }
        let takes = *drag
            .takes
            .entry(folder.clone())
            .or_insert_with(|| validate(&drag.request, &folder, None));
        if takes != Validity::Ok {
            return None;
        }
        let from = drag.request.from_dir.clone();
        let choice = self.drop_choice(&from, &folder, mods, allowed);
        if !matches!(choice, DropChoice::Refuse(_))
            && let Some(drag) = self.drag_mut(id)
        {
            drag.shown = Some(folder.clone());
        }
        Some(DropOffer { folder, choice })
    }

    /// What a drop of items from `from` (their folder, or one of them) into `folder` does, with
    /// the keys `mods`, the setting, and a drag that `allowed` these (a drag of this window's
    /// allows a copy, a move and a link). The drives are those of the sidebar, which a worker found (none
    /// known yet: another drive), looked at only for the system's way. An archive counts as a drive
    /// of its own, and what goes into one or out of it is copied unless the keys say otherwise, also
    /// where drops move: the originals stay. What is in one that takes no changes comes out as a
    /// copy, whatever the keys and the setting.
    pub(super) fn drop_choice(
        &self,
        from: &VPath,
        folder: &VPath,
        mods: DragMods,
        allowed: Effects,
    ) -> DropChoice {
        if self.stays(from) {
            return drop_rule::only_copy(allowed);
        }
        let allowed = allowed_at(Some(from), folder, allowed);
        let crosses = from.holder() != folder.holder();
        let default = match self.drag_default {
            DragDefault::Move if crosses => DragDefault::Copy,
            default => default,
        };
        let same_volume = || {
            if crosses || from.holder().is_some() {
                return !crosses;
            }
            let drives: Vec<PathBuf> = self
                .places
                .iter()
                .filter(|place| place.kind == PlaceKind::Drive)
                .filter_map(|place| place.path.as_local().map(Path::to_path_buf))
                .collect();
            match (from.as_local(), folder.as_local()) {
                (Some(from), Some(folder)) => drop_rule::same_volume(from, folder, &drives),
                _ => false,
            }
        };
        drop_rule::choose(Os::CURRENT, default, mods, allowed, same_volume)
    }

    /// Whether the items of `from` stay where they are whatever is done with them: it is in an
    /// archive that takes no changes.
    fn stays(&self, from: &VPath) -> bool {
        from.holder().is_some() && !self.changes(from)
    }

    /// Why the place `spot` does not take the items of the drag whose payload carries `id`,
    /// for the window to say while the drag hovers there: one of them, or a folder inside one
    /// ([`Validity::IntoSource`]), or the folder they are in ([`Validity::SameFolder`]), or a
    /// list of what is below a folder, but on the row of a folder ([`Validity::DeepList`]).
    /// `None` where they would go, for a place that is no folder (any more), for the payload of
    /// another drag, and while a window shows over the main window or the app ends.
    pub fn drop_refused(&mut self, id: u64, spot: DropSpot) -> Option<Validity> {
        if self.modal.is_some() || self.quitting {
            return None;
        }
        let folder = self.spot_folder(spot)?;
        let deep = self.deep_list_at(spot);
        let to_trash = self.trash_spot(spot);
        let changes = self.takes_items(&folder);
        let drag = self.drag_mut(id)?;
        let from_archive = drag.request.from_dir.holder().is_some();
        if to_trash && from_archive {
            return Some(Validity::FromArchive);
        }
        if to_trash && drag.no_trash.is_some() {
            return drag.no_trash;
        }
        if deep && !changes && folder.holder().is_some() {
            return Some(Validity::InArchive);
        }
        if deep {
            return Some(Validity::DeepList);
        }
        let takes = *drag
            .takes
            .entry(folder.clone())
            .or_insert_with(|| validate(&drag.request, &folder, None));
        (takes != Validity::Ok).then_some(takes)
    }

    /// The drag whose payload carries `id` was dropped on `spot`: a place that takes them gets
    /// their transfer as the keys held and the setting choose ([`DropOffer::choice`]), which
    /// asks about a name that is taken, or the menu of 놓을 때 묻기 ([`MenuShown::AskDrop`]),
    /// and the drag is over (one drop each). Elsewhere, and where the keys refuse the drop,
    /// nothing happens. Nor where the rows changed under a still pointer since the last hover (a
    /// folder's watch), so that `spot` now holds another folder than the one the window showed,
    /// one that may not take them at all: a notice says so, and the next hover shows where a
    /// drop goes.
    pub fn drop_items(&mut self, id: u64, spot: DropSpot) -> Vec<Effect> {
        self.drop_with(id, spot, self.drag_mods, Effects::ALL, false)
    }

    /// [`AppState::drop_items`] with the keys `mods` and a drag that `allowed` these, which asks
    /// with the menu of 놓을 때 묻기 whatever the keys and the setting when `ask` (a drop with the
    /// right button): a drag of rows that comes back through the system's drag (module
    /// `outside`).
    pub(super) fn drop_with(
        &mut self,
        id: u64,
        spot: DropSpot,
        mods: DragMods,
        allowed: Effects,
        ask: bool,
    ) -> Vec<Effect> {
        if let DropSpot::Favorites { index } = spot {
            return self.keep_dropped_rows(id, index, mods);
        }
        if spot == DropSpot::Convert {
            return self.convert_dropped_rows(id);
        }
        if let Some(list) = self.gathered_spot(spot) {
            return self.gather_rows(id, spot, &list);
        }
        let shown = self.drag_ref(id).and_then(|drag| drag.shown.clone());
        let live = self.modal.is_none() && !self.quitting;
        let Some(offer) = self.offer_with(id, spot, mods, allowed) else {
            // The window showed a folder that takes them, and the place holds one that does not.
            if shown.is_some() && live {
                return vec![Effect::Notice(words::drop_moved().to_owned())];
            }
            // A list of the shell, one of what is below a folder and the inside of an archive
            // take nothing; the drop says why, as the hover did. A drop back where the drag began
            // is one the user gave up.
            let gave_up =
                matches!(spot, DropSpot::Pane { side, .. } if self.drag_side(id) == Some(side));
            return match self.drop_refused(id, spot) {
                Some(why @ Validity::ShellPlace) => Some(why),
                Some(
                    why @ (Validity::DeepList
                    | Validity::InArchive
                    | Validity::FromArchive
                    | Validity::FromCollection
                    | Validity::FromWearing),
                ) if !gave_up => Some(why),
                _ => None,
            }
            .map(|why| Effect::Notice(words::drop_refused(why)))
            .into_iter()
            .collect();
        };
        if shown.is_some_and(|shown| shown != offer.folder) {
            return vec![Effect::Notice(words::drop_moved().to_owned())];
        }
        // On the 휴지통 of the sidebar: the trash takes them, by the rules of Delete (a place
        // without a trash asks before a delete for good).
        if self.trash_spot(spot) {
            let Some((drag, _)) = self.take_drag(id) else {
                return Vec::new();
            };
            return vec![Effect::CheckTrash {
                paths: drag.request.sources,
            }];
        }
        let from = self.drag_ref(id).map(|drag| drag.request.from_dir.clone());
        let stays = from.as_ref().is_some_and(|from| self.stays(from));
        let allowed = allowed_at(from.as_ref(), &offer.folder, allowed);
        let choice = if ask && !stays {
            asked(allowed)
        } else {
            offer.choice
        };
        let mode = match choice {
            DropChoice::Do(DropEffect::Copy) => Some(TransferMode::Copy),
            DropChoice::Do(DropEffect::Move) => Some(TransferMode::Move),
            DropChoice::Ask | DropChoice::Do(DropEffect::Link) => None,
            // The keys or the drag refuse it.
            DropChoice::Refuse(_) => return Vec::new(),
        };
        let Some((drag, beside)) = self.take_drag(id) else {
            return Vec::new();
        };
        // The job of a drag from another window is asked for in the pane it lands on.
        let side = if beside {
            self.drop_side(spot)
        } else {
            drag.side
        };
        if choice == DropChoice::Do(DropEffect::Link) {
            return Self::drop_links(&drag.request.sources, &offer.folder, side);
        }
        let Some(mode) = mode else {
            let asked = AskedDrop {
                one_is_dir: drag.request.folder_count == 1 && drag.request.sources.len() == 1,
                sources: drag.request.sources,
                folder: offer.folder,
                side,
                allowed,
            };
            let menu = ask_menu(&asked);
            self.asked_drop = Some(asked);
            return vec![menu];
        };
        self.drop_transfer(mode, &drag.request.sources, &offer.folder, side)
    }

    /// The collection, or the list of a label or a tag, that takes what is dropped on `spot`: that of a pane,
    /// but on the row of a folder, that of a tab, and one in the sidebar.
    pub(super) fn gathered_spot(&self, spot: DropSpot) -> Option<VPath> {
        self.spot_folder(spot).filter(is_gathered)
    }

    /// What such a list, at `list`, makes of the items `sources` that are dragged over it.
    pub(super) fn gather_hover(&self, list: &VPath, sources: &[VPath]) -> Hover {
        if self.modal.is_some() || self.quitting {
            return Hover::Nothing;
        }
        if let Some(what) = wears_at(list) {
            return self.gives_hover(what, sources);
        }
        let Some(collection) = self.collections().at(list) else {
            return Hover::Nothing;
        };
        // An item of an archive has no place of its own on a disk.
        if sources.iter().all(|source| source.as_local().is_none()) {
            return Hover::Refused(Validity::FromArchive);
        }
        let items = collection.items();
        if sources.iter().all(|source| items.has(source)) {
            return Hover::Refused(Validity::InCollection);
        }
        Hover::Collects {
            name: collection.name().to_owned(),
        }
    }

    /// The drag whose payload carries `id` was dropped on `spot`, which is the list of items of many places at
    /// `list`: its items are put in, or get the label, once a worker has looked at them, and stay where they
    /// are.
    fn gather_rows(&mut self, id: u64, spot: DropSpot, list: &VPath) -> Vec<Effect> {
        let Some(drag) = self.drag_ref(id) else {
            return Vec::new();
        };
        let elsewhere = |shown: &VPath| shown != list;
        match self.gather_hover(list, &drag.request.sources) {
            Hover::Collects { .. } | Hover::Gives { .. }
                if drag.shown.as_ref().is_some_and(elsewhere) =>
            {
                vec![Effect::Notice(words::drop_moved().to_owned())]
            }
            Hover::Gives { what, .. } => {
                let Some((drag, _)) = self.take_drag(id) else {
                    return Vec::new();
                };
                self.look_to_give(ToGive {
                    what,
                    paths: drag.request.sources,
                    left_out: 0,
                })
            }
            Hover::Collects { name } => {
                let Some((drag, _)) = self.take_drag(id) else {
                    return Vec::new();
                };
                self.collect(Collecting {
                    name,
                    paths: drag.request.sources,
                    left_out: 0,
                    into: self.shows_new_items(self.drop_side(spot), list),
                })
            }
            // A drop back where the drag began is one the user gave up.
            Hover::Refused(_) if matches!(spot, DropSpot::Pane { side, .. } if self.drag_side(id) == Some(side)) => {
                Vec::new()
            }
            Hover::Refused(why) => vec![Effect::Notice(words::drop_refused(why))],
            _ => Vec::new(),
        }
    }

    /// The menu of 놓을 때 묻기 chose `mode` (여기로 이동, 여기로 복사), or nothing (취소, and Esc
    /// or a click beside the menu, which the window tells the same): the drop it showed for gets
    /// that transfer, as a drop that chose it at once would, or is never made. The menu offers
    /// only what the drag allows ([`MenuShown::AskDrop`]); a choice it does not allow makes
    /// nothing, never the other transfer in its place. Nothing while a window shows over the
    /// main window or the app ends, as for a drop; nor once a press has readied another drag.
    /// The drop is answered once.
    pub fn drop_menu_chosen(&mut self, mode: Option<TransferMode>) -> Vec<Effect> {
        let (Some(asked), Some(mode)) = (self.asked_drop.take(), mode) else {
            return Vec::new();
        };
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let effect = match mode {
            TransferMode::Move => DropEffect::Move,
            TransferMode::Copy => DropEffect::Copy,
        };
        if !asked.allowed.contains(effect) {
            return Vec::new();
        }
        self.drop_transfer(mode, &asked.sources, &asked.folder, asked.side)
    }

    /// The menu of 놓을 때 묻기 chose 여기에 링크 만들기: the drop it showed for gets its links, as
    /// a drop with the keys for a link would. Nothing where the drag does not allow a link, while a
    /// window shows over the main window or the app ends. The drop is answered once.
    pub fn drop_menu_link(&mut self) -> Vec<Effect> {
        let Some(asked) = self.asked_drop.take() else {
            return Vec::new();
        };
        if self.modal.is_some() || self.quitting || !asked.allowed.contains(DropEffect::Link) {
            return Vec::new();
        }
        Self::drop_links(&asked.sources, &asked.folder, asked.side)
    }

    /// The job that makes the links a drop of `sources`, dragged from pane `side`, into `folder`
    /// submits: the shortcut of the system (the alias on macOS, a symbolic link on Linux) to each
    /// item, under the name its system gives it, numbered when that is taken (OPS-08).
    pub(super) fn drop_links(sources: &[VPath], folder: &VPath, side: usize) -> Vec<Effect> {
        match link_job(Os::CURRENT, drop_kind(Os::CURRENT), sources, folder) {
            Ok(spec) => vec![submit(spec, Some(side))],
            Err(error) => vec![Effect::Notice(words::cannot_transfer(error.kind()))],
        }
    }

    /// The transfer that a drop of `sources`, dragged from pane `side`, into `folder` submits:
    /// it asks about a name that is taken, and does about an item that fails what 보기 ▸ 설정
    /// says (XFER-09). A move is noted with how many items it carries, so that its end offers
    /// its undo ([`AppState::track`], DND-07).
    pub(super) fn drop_transfer(
        &mut self,
        mode: TransferMode,
        sources: &[VPath],
        folder: &VPath,
        side: usize,
    ) -> Vec<Effect> {
        let options = TransferOptions {
            conflict: ConflictPolicy::Ask,
            ..self.transfer_options(mode)
        };
        let sources = moving(mode, sources, folder);
        match TransferSpec::into_dir(mode, &sources, folder, options) {
            Ok(spec) => {
                let spec = JobSpec::Transfer(spec);
                if mode == TransferMode::Move {
                    self.drag_submits.push((spec.clone(), sources.len()));
                }
                vec![submit(spec, Some(side))]
            }
            Err(error) => vec![Effect::Notice(words::cannot_transfer(error.kind()))],
        }
    }

    /// The drag over the window (the one readied last, or a drag of another app while the system
    /// tells of one, module `outside`) has rested on `spot` for [`SPRING_DELAY`] (머무르면 열기,
    /// DND-08), as the controller's timer tells: the row of a folder opens that folder in its
    /// pane (in a new tab beside a pinned one), a tab shows, a closed folder of the tree opens.
    /// The drag goes on, and a drop goes by what shows then; the pane with the keys keeps them.
    ///
    /// Only the folder the last hover showed opens, the one the timer counted for: the rows under
    /// a still pointer may have changed since (a watch, a job that ended, a listing that came, a
    /// folder of the tree above that opened), and another folder at `spot` now opens nothing, as
    /// a drop there would not be made ([`AppState::drop_items`]). Nothing either where a drop
    /// would not take the items ([`AppState::drop_offer`] is `None`: one of them or a folder
    /// inside one, the folder they are in, while a window shows over the main window or the app
    /// ends), on a row that is no folder or below the rows, on a tab that shows already, or on a
    /// folder of the tree that is open or has no folders.
    pub fn drag_rests(&mut self, spot: DropSpot) -> Vec<Effect> {
        let shown = self.shown_folder();
        let Some(folder) = self
            .spot_folder(spot)
            .filter(|folder| Some(folder) == shown.as_ref())
        else {
            return Vec::new();
        };
        if !self.still_takes(spot) {
            return Vec::new();
        }
        match spot {
            // The folder of a row that is no folder's is the pane's own, which shows already.
            DropSpot::Pane { side, row: Some(_) } if folder != *self.tab(side).location() => {
                load(self.navigate_shown(side, folder))
            }
            DropSpot::Pane { .. } | DropSpot::Favorites { .. } | DropSpot::Convert => Vec::new(),
            DropSpot::Tab { side, index } => {
                let pane = &mut self.panes[side];
                if pane.active() != index {
                    pane.select_tab(index);
                }
                Vec::new()
            }
            DropSpot::Tree { tree, row } => {
                let Some(shown) = self.trees.get(tree) else {
                    return Vec::new();
                };
                // A closed row with a chevron, as the sidebar shows it.
                let opens = shown.rows().get(row).is_some_and(|row| {
                    !row.expanded && (row.has_children_unknown || row.has_children)
                });
                match shown.node_at(row) {
                    Some(node) if opens => {
                        self.with_tree(tree, |shown| shown.toggle(node).into_iter().collect())
                    }
                    _ => Vec::new(),
                }
            }
        }
    }

    /// The drag of rows under way left the window, and the system carries it on to other apps
    /// (DND-05 보내기): the local paths of its items and its id, for the system's drag. `None`,
    /// and the drag stays the window's, for no drag readied (or one dropped already), for a drag
    /// that went out once already (never twice), for one of items that have no local path, and
    /// while a window shows over the main one or the app ends. A drag that goes out makes no
    /// click of its press ([`AppState::release_row`]).
    ///
    /// The drag stays readied under its id: the system's drag may come back over the window,
    /// where it is this drag of rows ([`AppState::outside_drop`]), until it ends
    /// ([`AppState::drag_out_ended`]).
    pub fn drag_leaves_window(&mut self) -> Option<DragOut> {
        if self.modal.is_some() || self.quitting {
            return None;
        }
        let drag = self.drag.as_mut().filter(|drag| !drag.out)?;
        let paths: Vec<PathBuf> = drag
            .request
            .sources
            .iter()
            .filter_map(|source| source.as_local().map(Path::to_path_buf))
            .collect();
        if paths.is_empty() {
            return None;
        }
        drag.out = true;
        let ours = drag.id;
        self.pending_click = None;
        Some(DragOut { paths, ours })
    }

    /// The drag of rows under way left the window and does not go on to other apps. When its items
    /// are in an archive, a notice says so, once: they are no files another app could take.
    pub fn drag_stays(&mut self) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let inside = |drag: &Drag| drag.request.sources.iter().any(|at| at.holder().is_some());
        let Some(drag) = self.drag.as_mut().filter(|drag| inside(drag) && !drag.told) else {
            return Vec::new();
        };
        drag.told = true;
        vec![Effect::Notice(words::archive_items_stay().to_owned())]
    }

    /// The system's drag that the drag of rows `ours` went on as
    /// ([`AppState::drag_leaves_window`], [`DragOut::ours`]) is over, and the app that took it
    /// did `done` (`None`: nothing). A drop back on the window, which made its own job then, is
    /// what that drop answered (`None` for a move on Windows; a copy, or on macOS the move its
    /// generic operation reads as). The app does nothing of it, whatever it was (a move
    /// included): it deletes nothing, since a move is the other app's to finish, and an app that
    /// only copied leaves a copy; the watch of a folder shows what changed. The drag is over.
    /// Nothing for a drag that never went out, nor for the end of an earlier drag, which comes
    /// late: a drag readied since stays.
    pub fn drag_out_ended(&mut self, ours: u64, done: Option<DropEffect>) -> Vec<Effect> {
        let _ = done;
        if self
            .drag
            .as_ref()
            .is_some_and(|drag| drag.out && drag.id == ours)
        {
            self.drag = None;
        }
        Vec::new()
    }

    /// Whether `spot` is the 휴지통 of the sidebar (a row of a tree whose place is the trash):
    /// a drop there sends the items to the trash (NAV-16), unlike a drop on the trash's own list,
    /// which takes nothing.
    pub(super) fn trash_spot(&self, spot: DropSpot) -> bool {
        let DropSpot::Tree { tree, row } = spot else {
            return false;
        };
        self.trees
            .get(tree)
            .and_then(|shown| shown.node(shown.node_at(row)?))
            .is_some_and(|node| {
                node.root.is_some()
                    && crate::format::shell_place_at(&node.path) == Some(rf_vfs::ShellPlace::Trash)
            })
    }

    /// Whether `spot` is a part of a list of what is below a folder that is no folder's row: a
    /// drop there would be in no folder the user can tell.
    pub(super) fn deep_list_at(&self, spot: DropSpot) -> bool {
        let DropSpot::Pane { side, row } = spot else {
            return false;
        };
        self.panes
            .get(side)
            .map(Pane::active_tab)
            .is_some_and(|tab| {
                let row = row.and_then(|row| tab.visible().get(row));
                tab.deep().is_some() && row.is_none_or(|entry| entry.kind != EntryKind::Dir)
            })
    }

    /// The pane of this window the drag whose payload carries `id` began in; `None` for one of
    /// another window.
    fn drag_side(&self, id: u64) -> Option<usize> {
        self.drag
            .as_ref()
            .filter(|drag| drag.id == id)
            .map(|drag| drag.side)
    }

    /// The folder a drop on `spot` puts the items into; `None` for a row or a tab that is not
    /// there (any more).
    pub(super) fn spot_folder(&self, spot: DropSpot) -> Option<VPath> {
        match spot {
            DropSpot::Pane { side, row } => {
                let tab = self.panes.get(side)?.active_tab();
                match row.and_then(|row| tab.visible().get(row)) {
                    // A folder that is not there (any more), in a collection, takes nothing.
                    Some(entry) if entry.kind == EntryKind::Dir && entry.missing.is_none() => {
                        tab.path_of(entry)
                    }
                    _ => Some(tab.location().clone()),
                }
            }
            DropSpot::Tab { side, index } => self
                .panes
                .get(side)?
                .tabs()
                .get(index)
                .map(|tab| tab.location().clone()),
            DropSpot::Tree { tree, row } => {
                let shown = self.trees.get(tree)?;
                let id = shown.node_at(row)?;
                shown.node(id).map(|node| node.path.clone())
            }
            // Not a folder the items go into: they are kept as favorites, or stay where they are.
            DropSpot::Favorites { .. } | DropSpot::Convert => None,
        }
    }

    /// The pane a drop on `spot` is made in, for a drag that comes from outside the window's
    /// panes (another app's, another window's): the job it submits is asked for there.
    pub(super) fn drop_side(&self, spot: DropSpot) -> usize {
        match spot {
            DropSpot::Pane { side, .. } | DropSpot::Tab { side, .. } => side,
            DropSpot::Tree { tree, .. } => self.tree_pane(tree),
            DropSpot::Favorites { .. } | DropSpot::Convert => self.active,
        }
    }
}
