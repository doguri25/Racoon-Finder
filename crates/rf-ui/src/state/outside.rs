//! Files dragged from another app onto the window (DND-05 받기): File Explorer's, Finder's, or
//! winit's drop of files (Linux). A child of [`state`](super), so these methods see the fields of
//! [`AppState`].
//!
//! The system tells of the drag as it goes: where the pointer is, which the window turns into the
//! place under it ([`DropSpot`], the same as for a drag of rows), the keys held, what the drag
//! allows ([`Effects`]) and what it carries ([`DroppedItems`]). [`AppState::outside_over`] answers
//! at each move with what a drop there would do, for the system's pointer; the window shows what
//! [`AppState::outside_hover`] says, as it does for a drag of rows (the badge beside the pointer,
//! the frame of the place, the time of a rest, [`AppState::drag_rests`]).
//! [`AppState::outside_drop`] makes the drop, and [`AppState::outside_leave`] forgets the drag
//! that left the window.
//!
//! - **The keys are the system's.** winit forgets the modifier keys while another app has the
//!   focus, as it has during its drag, so the keys the system tells with each move choose, never
//!   [`AppState::modifiers_changed`]'s.
//! - **The paths** go through the clipboard's check (`local_paths`): a device's, a relative one,
//!   one that is not local is left out, and the drop tells how many, with the items the system
//!   itself left out ([`DroppedItems::skipped`], macOS's file URLs that name no path to read
//!   safely). A drag that carries nothing else is refused, and says why as it hovers.
//! - **Where they go** is the place's folder, as for a drag of rows: never one of them or a
//!   folder inside one, and the ones already in that folder stay where they are (DND-09), so a
//!   place where all of them are takes nothing.
//! - **What a drop does** is [`drop_rule::choose`](super::drop_rule::choose)'s: the keys, the
//!   setting, what the drag allows. The app's own job copies or moves, and asks about a name that
//!   is taken; the system is told what was done only as a mode (the controller's reply). A drop
//!   with the right button (File Explorer's) shows the menu of 놓을 때 묻기, as the setting 매번
//!   묻기 does. A move offers its undo once it is done (DND-07), as a dragged move does.
//! - **This app's own drag**, which went out of the window and came back through the system's
//!   drag (its id is [`DroppedItems::ours`]), is a drag of rows: the items of its press go, by
//!   [`AppState::drop_items`]'s way, with the keys the system tells.
//! - **A drag of rows from another window of the app** (DND-01, 창↔창) carries that window's
//!   drag id. The window it left tells the others what it carries while it is in flight
//!   ([`Flight`](super::Flight), [`AppState::drag_in_flight`]), so this window takes it the same
//!   way ([`DropSource::ThisApp`]): the rule between panes (a move by default, the keys and the
//!   setting), the items of its press, the folder they are in refused (DND-09), the 휴지통 of the
//!   sidebar and the list of favorites as for this window's rows. This window submits the job, so
//!   its end offers the undo here (DND-07).

use rf_core::VPath;
use rf_jobs::TransferMode;
use rf_platform::dnd::{DragMods, DropEffect, DroppedItems, Effects};

use super::clipboard::local_paths;
use super::drag::{AskedDrop, DropOffer, Hover, allowed_at, ask_menu, asked, dropped_effect};
use super::drop_rule::DropChoice;
use super::{AppState, Collecting, DropSource, DropSpot, Effect, NoConvert, ToGive};
use crate::collections::collection_path;
use crate::dialogs::stem_end;
use crate::gathered::{is_gathered, wearing_path};
use crate::pick::{Validity, goes_into_itself};
use crate::words;

/// Whether `path`, of which another app told no more, has the name of a folder: one that ends in
/// no kind of file (`여행`, `2026.12`). It only names an archive of the item.
fn named_as_a_folder(path: &VPath) -> bool {
    let Some(name) = path.file_name() else {
        return true;
    };
    let name = name.to_string_lossy();
    let kind = &name[stem_end(&name, false)..];
    !(kind.chars().skip(1).all(|c| c.is_ascii_alphanumeric())
        && kind.contains(|c: char| c.is_ascii_alphabetic()))
}

/// A drag of another app over the window, as the system told of it last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Outside {
    /// What it carries: a drag that carries other items is another drag.
    items: DroppedItems,
    /// Its paths that the app takes, as local addresses.
    pub(super) sources: Vec<VPath>,
    /// The keys held and what it allows at the last hover, which a rest checks again with.
    mods: DragMods,
    allowed: Effects,
    /// The folder the last hover showed the items would go into; `None` after a hover where
    /// nothing takes them. This app's own drag keeps it in its [`Drag`](super::Drag).
    shown: Option<VPath>,
    /// What the button of 바꾸기 makes of them; `None` before the drag was over it.
    pub(super) converts: Option<Result<(), NoConvert>>,
}

impl AppState {
    /// A drag of another app carrying `items`, with the keys `mods` held and allowing `allowed`,
    /// hovers over `spot` (`None`: where nothing takes drops): what a drop there would do, for
    /// the system's pointer; `None` where it would do nothing (no place, a place that refuses the
    /// items, keys that ask for what the drag does not allow, no path to
    /// take, while a window shows over the main one or the app ends). See
    /// [`AppState::outside_hover`].
    pub fn outside_over(
        &mut self,
        spot: Option<DropSpot>,
        items: &DroppedItems,
        mods: DragMods,
        allowed: Effects,
    ) -> Option<DropEffect> {
        self.outside_hover(spot, items, mods, allowed)
            .effect(allowed)
    }

    /// What the place `spot` makes of a drag of another app (see [`AppState::outside_over`]), for
    /// the window to show as it shows a drag of rows. The drag notes the folder it would go into,
    /// unless the keys or what it allows refuse the drop there, for a rest there and for its drop.
    pub fn outside_hover(
        &mut self,
        spot: Option<DropSpot>,
        items: &DroppedItems,
        mods: DragMods,
        allowed: Effects,
    ) -> Hover {
        self.note_outside(items, mods, allowed);
        if let Some(id) = self.ours(items.ours) {
            let Some(spot) = spot else {
                if let Some(drag) = self.drag_mut(id) {
                    drag.shown = None;
                }
                return Hover::Nothing;
            };
            return self.hover_with(id, spot, mods, allowed);
        }
        // A drag that names nothing of files is none the window knows; one whose items were
        // all left out (by the system, or by the check of the paths) is refused, saying why.
        let sources = self
            .outside
            .as_ref()
            .filter(|_| !items.paths.is_empty() || items.skipped > 0)
            .map(|outside| outside.sources.clone());
        let hover = if let (Some(spot), Some(sources)) = (spot, sources) {
            match spot {
                DropSpot::Favorites { index } => self.foreign_keep_hover(&sources, index, mods),
                DropSpot::Convert => self.convert_hover_foreign(),
                _ => self.foreign_hover(&sources, spot, mods, allowed),
            }
        } else {
            Hover::Nothing
        };
        let shown = match &hover {
            Hover::Takes(offer) if !matches!(offer.choice, DropChoice::Refuse(_)) => {
                Some(offer.folder.clone())
            }
            Hover::Collects { name } => Some(collection_path(name)),
            Hover::Gives { what, .. } => Some(wearing_path(what)),
            _ => None,
        };
        if let Some(outside) = self.outside.as_mut() {
            outside.shown = shown;
        }
        hover
    }

    /// A drag of another app carrying `items`, with the keys `mods` held and allowing `allowed`,
    /// was dropped on `spot`, with the right button (`right_button`) or not: what was done, for
    /// the system (`None` for nothing, and for the menu of 놓을 때 묻기, whose choice comes later),
    /// and the effects that do it. A place that takes the items gets their transfer as the keys,
    /// the setting and what the drag allows choose, or the menu, which a drop with the right
    /// button always shows; the items already in its folder stay out of it, and a notice tells of
    /// the paths left out. Nothing where the place refuses them or the keys refuse the drop, while
    /// a window shows over the main one or the app ends; nor where the rows changed under a still
    /// pointer since the last hover, so that `spot` holds another folder than the one the window
    /// showed (a notice says so, as for a drag of rows). The drag is over.
    pub fn outside_drop(
        &mut self,
        spot: Option<DropSpot>,
        items: DroppedItems,
        mods: DragMods,
        allowed: Effects,
        right_button: bool,
    ) -> (Option<DropEffect>, Vec<Effect>) {
        // What the hovers of this drag showed, if the system told of them.
        let hovered = self.outside.take().filter(|outside| outside.items == items);
        let DroppedItems {
            paths,
            ours,
            skipped,
        } = items;
        if let Some(id) = self.ours(ours) {
            let effects = spot
                .map(|spot| self.drop_with(id, spot, mods, allowed, right_button))
                .unwrap_or_default();
            // Another window's drag is over here, dropped or not.
            self.beside_drag = None;
            return (dropped_effect(&effects), effects);
        }
        let Some(spot) = spot.filter(|_| self.modal.is_none() && !self.quitting) else {
            return (None, Vec::new());
        };
        let (sources, left_out) = local_paths(&paths);
        // The items the system left out (macOS) are told with the paths the app does not take.
        let left_out = left_out + skipped;
        if sources.is_empty() {
            let told = (left_out > 0).then(|| Effect::Notice(words::dropped_skipped(left_out)));
            return (None, told.into_iter().collect());
        }
        // Nothing is done with the files themselves, which the other app is told.
        let only = |mut effects: Vec<Effect>| {
            let told = (left_out > 0).then(|| words::dropped_left_out(left_out));
            effects.extend(told.map(Effect::Notice));
            (None, effects)
        };
        // The list of favorites keeps folders and moves nothing: the other app is told that
        // nothing was done, so it deletes nothing. Which of the paths are folders is for a worker
        // to find ([`Effect::KeepDropped`]); the UI thread never looks at them.
        if let DropSpot::Favorites { index } = spot {
            let verdict = Self::keep_verdict(true, sources.len(), index, mods);
            if !matches!(verdict, Hover::Keeps { .. }) {
                return (None, Vec::new());
            }
            return only(vec![Effect::KeepDropped {
                generation: self.kept.generation,
                sources,
                index,
            }]);
        }
        // The button of 바꾸기 makes new files of them.
        if spot == DropSpot::Convert {
            return only(self.convert_dropped_foreign(sources));
        }
        let shown = hovered.and_then(|outside| outside.shown);
        let offer = match self.foreign_hover(&sources, spot, mods, allowed) {
            // A collection and a label move nothing either: the other app is told that nothing was done.
            hover @ (Hover::Collects { .. } | Hover::Gives { .. }) => {
                return (
                    None,
                    self.gather_dropped(hover, spot, shown, sources, left_out),
                );
            }
            Hover::Takes(offer) if shown.as_ref().is_none_or(|shown| *shown == offer.folder) => {
                offer
            }
            // The window showed a folder that takes them, and the place holds another one.
            _ if shown.is_some() => {
                return (None, vec![Effect::Notice(words::drop_moved().to_owned())]);
            }
            _ => return (None, Vec::new()),
        };
        let side = self.drop_side(spot);
        let DropOffer { folder, choice } = offer;
        let allowed = allowed_at(None, &folder, allowed);
        let choice = if right_button { asked(allowed) } else { choice };
        // The items already there stay where they are (DND-09).
        let sources: Vec<VPath> = sources
            .into_iter()
            .filter(|source| source.parent().as_ref() != Some(&folder))
            .collect();
        let mut effects = match choice {
            DropChoice::Do(DropEffect::Copy) => {
                self.drop_transfer(TransferMode::Copy, &sources, &folder, side)
            }
            DropChoice::Do(DropEffect::Move) => {
                self.drop_transfer(TransferMode::Move, &sources, &folder, side)
            }
            DropChoice::Ask => {
                let asked = AskedDrop {
                    one_is_dir: matches!(sources.as_slice(), [one] if named_as_a_folder(one)),
                    sources,
                    folder,
                    side,
                    allowed,
                };
                let menu = ask_menu(&asked);
                self.asked_drop = Some(asked);
                vec![menu]
            }
            DropChoice::Do(DropEffect::Link) => Self::drop_links(&sources, &folder, side),
            // The keys refuse it, or the drag allows nothing it would do.
            DropChoice::Refuse(_) => return (None, Vec::new()),
        };
        let done = dropped_effect(&effects);
        if left_out > 0 {
            effects.push(Effect::Notice(words::dropped_left_out(left_out)));
        }
        (done, effects)
    }

    /// The drag of another app left the window without a drop: it is forgotten, and nothing it
    /// rested on opens.
    pub fn outside_leave(&mut self) {
        self.outside = None;
        self.beside_drag = None;
    }

    /// The folder the last hover of the drag over the window showed the items would go into: a
    /// drag of another app's while the system tells of one, else the drag readied last (this
    /// app's own through the system too).
    pub(super) fn shown_folder(&self) -> Option<VPath> {
        let id = match &self.outside {
            Some(outside) => match self.ours(outside.items.ours) {
                Some(id) => id,
                None => return outside.shown.clone(),
            },
            None => self.drag_id(),
        };
        self.drag_ref(id).and_then(|drag| drag.shown.clone())
    }

    /// Whether the place `spot` still takes the items of the drag over the window, with the keys
    /// and what it allowed at its last hover (see [`AppState::shown_folder`]).
    pub(super) fn still_takes(&mut self, spot: DropSpot) -> bool {
        let outside = self.outside.as_ref().map(|outside| {
            let sources = outside.sources.clone();
            (
                self.ours(outside.items.ours),
                outside.mods,
                outside.allowed,
                sources,
            )
        });
        let hover = match outside {
            Some((Some(id), mods, allowed, _)) => self.hover_with(id, spot, mods, allowed),
            Some((None, mods, allowed, sources)) => {
                self.foreign_hover(&sources, spot, mods, allowed)
            }
            None => self.drop_hover(self.drag_id(), spot),
        };
        matches!(hover, Hover::Takes(_) | Hover::Collects { .. })
    }

    /// The id of a drag of rows, when a drag of the system's is one ([`AppState::drop_source`]):
    /// `ours` is the id the system's drag carries ([`DroppedItems::ours`]), for a drag of rows
    /// carried out of this window and back, or out of another window of the app.
    fn ours(&self, ours: Option<u64>) -> Option<u64> {
        match self.drop_source(ours) {
            DropSource::ThisWindow | DropSource::ThisApp { .. } => ours,
            DropSource::Other => None,
        }
    }

    /// Notes the drag of another app that carries `items`: a new one, or the keys and what it
    /// allows now.
    fn note_outside(&mut self, items: &DroppedItems, mods: DragMods, allowed: Effects) {
        match self.outside.as_mut() {
            Some(outside) if outside.items == *items => {
                outside.mods = mods;
                outside.allowed = allowed;
            }
            _ => {
                let (sources, _) = local_paths(&items.paths);
                self.outside = Some(Outside {
                    items: items.clone(),
                    sources,
                    mods,
                    allowed,
                    shown: None,
                    converts: None,
                });
            }
        }
    }

    /// What the gap `index` of the list of favorites makes of `sources`, the paths of another
    /// app's drag that the app takes. Whether they are folders is not looked at (a path tells
    /// nothing of it, and the UI thread never touches the disk): the answer is that they are kept,
    /// and a worker keeps the folders among them at the drop.
    fn foreign_keep_hover(&self, sources: &[VPath], index: Option<usize>, mods: DragMods) -> Hover {
        if self.modal.is_some() || self.quitting {
            return Hover::Nothing;
        }
        Self::keep_verdict(true, sources.len(), index, mods)
    }

    /// `sources` were dropped on `spot`, a list of items of many places, which makes `hover` of them: they go
    /// into the collection, or get the label. Nothing when the window `shown` another list there.
    fn gather_dropped(
        &mut self,
        hover: Hover,
        spot: DropSpot,
        shown: Option<VPath>,
        paths: Vec<VPath>,
        left_out: usize,
    ) -> Vec<Effect> {
        let list = match &hover {
            Hover::Collects { name } => collection_path(name),
            Hover::Gives { what, .. } => wearing_path(what),
            _ => return Vec::new(),
        };
        if shown.is_some_and(|shown| shown != list) {
            return vec![Effect::Notice(words::drop_moved().to_owned())];
        }
        match hover {
            Hover::Gives { what, .. } => self.look_to_give(ToGive {
                what,
                paths,
                left_out,
            }),
            Hover::Collects { name } => {
                let into = self.shows_new_items(self.drop_side(spot), &list);
                self.collect(Collecting {
                    name,
                    paths,
                    left_out,
                    into,
                })
            }
            _ => Vec::new(),
        }
    }

    /// What the place `spot` makes of `sources`, the paths of another app's drag that the app
    /// takes, with the keys `mods` and a drag that `allowed` these.
    fn foreign_hover(
        &self,
        sources: &[VPath],
        spot: DropSpot,
        mods: DragMods,
        allowed: Effects,
    ) -> Hover {
        if self.modal.is_some() || self.quitting {
            return Hover::Nothing;
        }
        let Some(folder) = self.spot_folder(spot) else {
            return Hover::Nothing;
        };
        let Some(first) = sources.first() else {
            return Hover::NoPaths;
        };
        if is_gathered(&folder) {
            return self.gather_hover(&folder, sources);
        }
        // The 휴지통 of the sidebar takes this window's rows alone.
        if self.trash_spot(spot) {
            return Hover::Refused(Validity::ForeignToTrash);
        }
        if self.deep_list_at(spot) {
            return Hover::Refused(Validity::DeepList);
        }
        if let Some(refused) = refusal(sources, &folder, self.takes_items(&folder)) {
            return Hover::Refused(refused);
        }
        let choice = self.drop_choice(first, &folder, mods, allowed);
        Hover::Takes(DropOffer { folder, choice })
    }
}

/// Why `folder` does not take `sources`: it is a place of the shell (the files of another app go
/// to no list of the shell, not even to 휴지통: that app's own way deletes its files) or in an
/// archive that takes no changes (`takes`), one of them is it or holds it, or all of them are in it
/// already (DND-09: a drop back where they are does nothing).
fn refusal(sources: &[VPath], folder: &VPath, takes: bool) -> Option<Validity> {
    if !crate::tree::holds_folders(folder) {
        return Some(Validity::ShellPlace);
    }
    if !takes {
        return Some(Validity::InArchive);
    }
    if sources
        .iter()
        .any(|source| goes_into_itself(source, folder))
    {
        return Some(Validity::IntoSource);
    }
    sources
        .iter()
        .all(|source| source.parent().as_ref() == Some(folder))
        .then_some(Validity::SameFolder)
}
