//! The labels and tags ([`crate::stickers`]) as a window knows them, and what Ctrl+Z and Ctrl+Y do next: the
//! last thing that was done, be it a change of a collection, one of labels and tags, or a job.
//!
//! The windows of the app have the labels and tags in common, and each hears of every change
//! ([`AppState::set_stickers`]). None is made here, since their file may still be read, or a worker take them
//! along with the files of a job: the window asks for it ([`Effect::TurnStickers`]), and hears how it went
//! ([`AppState::stickers_turned`]).

use std::sync::Arc;

use super::{AppState, Effect};
use crate::stickers::Stickers;
use crate::stickers::past::{Said, Turned};
use crate::words;

/// What an undo undoes next, or a redo does again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToTurn {
    /// The change of a collection with this number.
    Collection(u64),
    /// A change of labels or tags: what it is called, and its stamp.
    Stickers(Said, u64),
    Job,
}

impl AppState {
    /// The labels and tags of all items, as this window knows them.
    pub fn stickers(&self) -> &Arc<Stickers> {
        &self.stickers
    }

    /// They are `stickers` from now on, in all windows.
    pub fn set_stickers(&mut self, stickers: Arc<Stickers>) {
        self.stickers = stickers;
    }

    /// What Ctrl+Z undoes now: the last thing that was done, when it can be.
    pub(super) fn to_undo(&self) -> Option<ToTurn> {
        let order = self.history.order;
        let collection = self.collections.step_to_undo(order);
        let collection = collection.map(|step| (step.stamp, ToTurn::Collection(step.id)));
        let stickers = self.stickers.step_to_undo(order);
        let stickers = stickers.map(|step| (step.stamp, ToTurn::Stickers(step.what, step.stamp)));
        let job = self.can_undo_job().then_some(ToTurn::Job);
        later(collection, stickers).or(job)
    }

    /// What Ctrl+Y does again now: what was undone last, when nothing new was done since.
    pub(super) fn to_redo(&self) -> Option<ToTurn> {
        let order = self.history.order;
        let newest = self.stickers.newest_step();
        let collection = self.collections.step_to_redo(order);
        let collection = collection.filter(|step| step.stamp > newest);
        let collection = collection.map(|step| (step.stamp, ToTurn::Collection(step.id)));
        let newest = self.collections.newest_step();
        let stickers = self.stickers.step_to_redo(order);
        let stickers = stickers.filter(|step| step.stamp > newest);
        let stickers = stickers.map(|step| (step.stamp, ToTurn::Stickers(step.what, step.stamp)));
        let job = self.can_redo_job().then_some(ToTurn::Job);
        later(collection, stickers).or(job)
    }

    /// What an undo is called now, when it is of labels or tags.
    pub fn undoes(&self) -> Option<Said> {
        match self.to_undo()? {
            ToTurn::Stickers(what, _) => Some(what),
            ToTurn::Collection(_) | ToTurn::Job => None,
        }
    }

    /// Asks that the last change of labels and tags, which has the number `stamp`, is undone, or the one that
    /// was undone last done `again`.
    pub(super) fn turn_stickers(&mut self, again: bool, stamp: u64) -> Vec<Effect> {
        self.toast = None;
        let order = self.history.order;
        vec![Effect::TurnStickers {
            again,
            order,
            stamp,
        }]
    }

    /// What this window asked for was undone, or done `again`, as `turned` says: a notice tells.
    pub fn stickers_turned(&self, turned: &Turned, again: bool) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let text = words::stickers_turned(turned.what, turned.paths.len(), again);
        vec![Effect::Notice(text)]
    }
}

/// The one of two steps that came later, by their stamps.
fn later(one: Option<(u64, ToTurn)>, other: Option<(u64, ToTurn)>) -> Option<ToTurn> {
    let later = one.into_iter().chain(other).max_by_key(|(stamp, _)| *stamp);
    later.map(|(_, step)| step)
}
