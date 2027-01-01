//! What is done to the labels and tags in its turn, one after another: they go with what each job did to
//! files ([`Stickers::follow_heard`]), to items as the user gives them ([`Stickers::change_in_step`]) or to all
//! that have one ([`Everywhere`]), and back with an undo ([`Stickers::turn`]). Most of it takes no time,
//! and is done at once. What takes longer, or has to ask a disk first, is done by a worker to a copy, which is
//! taken when nothing else was done to them meanwhile, and made again otherwise. While it is under way, the
//! next ones wait, and so does what other workers found out.

use std::collections::{HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rf_core::VPath;
use rf_jobs::{HistoryOrder, JobReport};

use super::super::{Controller, Posted, with};
use super::{Held, KeptStickers, Since};
use crate::loader::{Proved, Snapshot};
use crate::path_key::way_key;
use crate::state::{AppState, Everywhere, Gave, Giving, StickerWork};
use crate::stickers::disks::DiskSeen;
use crate::stickers::follow::Followed;
use crate::stickers::past::{Said, Turned};
use crate::stickers::{LabelChange, Stickers, Tag, Targets, Wears};
use crate::windows::{self, WindowId};
use crate::words;

/// How long a worker waits for the disks that nobody has seen yet. What is on one that does not answer stays
/// as it is known.
const DISKS_WITHIN: Duration = Duration::from_secs(10);
/// So often something else may be done while a worker is at it. Then the thread of the windows does it, which
/// may take a moment: a user who labels one file after another would keep it waiting for ever.
const MOST_IN_VAIN: u8 = 3;
/// The most items whose labels the thread of the windows gives, or gives back, itself.
const MUCH_TO_TURN: usize = 2_000;
/// The most places that are kept of what one job changed, and of how many jobs.
const MOST_PLACES: usize = 10_000;
const MOST_JOBS: usize = 64;

/// What waits for its turn.
#[derive(Clone, Debug)]
pub(super) enum Turn {
    /// The job of the report has ended, which was `heard` of then.
    Job {
        report: Arc<JobReport>,
        heard: SystemTime,
    },
    Step(Asked),
    Give(Given),
    Every(Every),
    /// What a worker found out about the disks, which knew `since` as it was asked.
    Told {
        since: Since,
        proved: Proved,
    },
    /// A worker that knew `since` as it was asked found that the items at `gone` are not there, which a job was
    /// to delete whose end was `heard` of then.
    Gone {
        since: Since,
        gone: Vec<VPath>,
        heard: SystemTime,
    },
}

/// The user wants a change of labels or tags undone, or done `again`.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked {
    again: bool,
    /// What the engine's history was then.
    order: HistoryOrder,
    /// Which change, by its [`Step::stamp`](crate::stickers::past::Step::stamp).
    stamp: u64,
    when: SystemTime,
    /// The window that is told how it went.
    from: WindowId,
}

/// The user wants items to have labels or tags, or not to have them any more.
#[derive(Clone, Debug)]
pub(super) struct Given {
    asked: Giving,
    when: SystemTime,
    /// The window that is told how it went.
    from: WindowId,
}

impl Given {
    fn is_much(&self, all: &Stickers) -> bool {
        let items = self.asked.targets.iter().map(|one| one.names.len());
        // The items that are away are found among all that have it.
        let at = self.asked.at.as_ref().filter(|at| !at.away.is_empty());
        let gone_through = at.map_or(0, |at| all.count(&at.told.what));
        items.sum::<usize>() + gone_through > MUCH_TO_TURN
    }

    fn do_to(&self, all: &mut Stickers) -> Did {
        all.asked_at(Some(self.when));
        let gave = self.asked.do_to(all);
        all.asked_at(None);
        let change = &self.asked.change;
        let gives = matches!(change.label, LabelChange::Toggle(_) | LabelChange::Give(_))
            || !change.add.is_empty();
        Did::Given {
            gave,
            from: self.from,
            places: if gives {
                places_of(&self.asked.targets)
            } else {
                Vec::new()
            },
        }
    }
}

/// The user wants something done to all items that wear one label or one tag.
#[derive(Clone, Debug)]
pub(super) struct Every {
    asked: Everywhere,
    when: SystemTime,
    /// The window that is told how it went.
    from: WindowId,
}

impl Every {
    fn is_much(&self, all: &Stickers) -> bool {
        all.count(&self.asked.what()) > MUCH_TO_TURN
    }

    fn do_to(&self, all: &mut Stickers) -> Did {
        all.asked_at(Some(self.when));
        let gave = self.asked.do_to(all);
        all.asked_at(None);
        Did::Given {
            gave,
            from: self.from,
            places: Vec::new(),
        }
    }
}

/// Where the items `targets` are.
fn places_of(targets: &[Targets]) -> Vec<VPath> {
    let each = targets.iter().flat_map(|one| {
        let names = one.names.iter();
        names.filter_map(|(name, _)| VPath::local(one.folder.as_local()?.join(name)).ok())
    });
    each.collect()
}

/// What came of a turn.
#[derive(Debug)]
enum Did {
    Followed {
        followed: Followed,
        heard: SystemTime,
    },
    /// Nothing was undone when something else came before it.
    Turned {
        asked: Asked,
        turned: Option<Turned>,
    },
    Given {
        gave: Gave,
        from: WindowId,
        /// Where the items are whose disks are to be asked for what tells them from others.
        places: Vec<VPath>,
    },
    Nothing,
}

impl Turn {
    /// Whether the window cannot wait for it, which wears `all`.
    fn takes_long(&self, all: &Stickers) -> bool {
        match self {
            Turn::Job { report, .. } => {
                all.follows() && (all.is_much(report) || !all.to_ask(report).is_empty())
            }
            Turn::Step(asked) => all.items_to_turn(asked.again) > MUCH_TO_TURN,
            Turn::Give(given) => given.is_much(all),
            Turn::Every(every) => every.is_much(all),
            Turn::Told { .. } | Turn::Gone { .. } => false,
        }
    }

    fn do_to(&self, all: &mut Stickers) -> Did {
        match self {
            Turn::Job { report, heard } => Did::Followed {
                followed: all.follow_heard(report, Some(*heard)),
                heard: *heard,
            },
            Turn::Step(asked) => {
                let next = if asked.again {
                    all.step_to_redo(asked.order)
                } else {
                    all.step_to_undo(asked.order)
                };
                let is_next = next.is_some_and(|step| step.stamp == asked.stamp);
                all.asked_at(Some(asked.when));
                let turned = is_next.then(|| all.turn(asked.again, asked.order));
                all.asked_at(None);
                Did::Turned {
                    asked: *asked,
                    turned: turned.flatten(),
                }
            }
            Turn::Give(given) => given.do_to(all),
            Turn::Every(every) => every.do_to(all),
            Turn::Told { .. } | Turn::Gone { .. } => Did::Nothing,
        }
    }
}

/// Does all of `turns` to `all`, as the app ends. Nobody asks a disk any more, nor looks at a file.
pub(super) fn do_all(turns: &[Turn], all: &mut Stickers) {
    for turn in turns {
        turn.do_to(all);
    }
}

/// The places that the jobs of this run changed the labels of. What a worker found at one of them before it was
/// known of the job may be of what was there before.
#[derive(Debug, Default)]
pub(super) struct Followings {
    /// How many jobs there were.
    count: usize,
    /// The places of the last of them, by their keys; `None` for one that changed too many.
    last: VecDeque<Option<HashSet<String>>>,
}

impl Followings {
    pub(super) fn count(&self) -> usize {
        self.count
    }

    /// One more job has changed what is at `places`.
    fn note(&mut self, places: &[VPath]) {
        self.count += 1;
        let keys = places.iter().filter_map(VPath::as_local).map(way_key);
        let few = places.len() <= MOST_PLACES;
        self.last.push_back(few.then(|| keys.collect()));
        if self.last.len() > MOST_JOBS {
            self.last.pop_front();
        }
    }

    /// Whether a job changed one of `places` since there were `count` of them, or may have.
    pub(super) fn touched<'p>(
        &self,
        count: usize,
        mut places: impl Iterator<Item = &'p VPath>,
    ) -> bool {
        let new = self.count.saturating_sub(count);
        if new > self.last.len() {
            return true;
        }
        let last = || self.last.iter().rev().take(new);
        last().any(Option::is_none)
            || new > 0
                && places.any(|place| {
                    let key = place.as_local().map(way_key);
                    key.is_some_and(|key| last().flatten().any(|places| places.contains(&key)))
                })
    }
}

/// What a worker made of the labels and tags with the first turn.
#[derive(Debug)]
struct Made {
    all: Arc<Stickers>,
    /// The serial of those that it was made of.
    of: u64,
    /// How many volumes had been ejected then.
    ejected: usize,
    /// The disks that it had to ask first.
    seen: Vec<DiskSeen>,
    did: Did,
}

impl KeptStickers {
    /// `turn` is done once all before it are.
    fn queue(&self, turn: Turn) {
        self.turns.borrow_mut().push_back(turn);
        self.asked.set(self.asked.get() + 1);
    }

    /// Whether something that the user asked for waits for its turn, or a worker is at it.
    fn user_waits(&self) -> bool {
        let is_users = |turn: &Turn| matches!(turn, Turn::Step(_) | Turn::Give(_) | Turn::Every(_));
        self.turns.borrow().iter().any(is_users)
    }

    /// Takes the first turn, which is done now.
    fn take_turn(&self) -> Option<Turn> {
        self.in_vain.set(0);
        self.turns.borrow_mut().pop_front()
    }

    /// Takes what a worker `made` with the first turn: what there was before, that turn, and what came of it.
    /// When something else was done to the labels and tags since, `made` comes back, and has to be made again.
    fn take_made(
        self: &Rc<Self>,
        made: Box<Made>,
    ) -> Result<(Arc<Stickers>, Option<Turn>, Did), Box<Made>> {
        self.working.set(false);
        let old = {
            let mut held = self.held.borrow_mut();
            let Held::Read(all) = &mut *held else {
                return Err(made);
            };
            if all.serial() != made.of || self.ejected.borrow().len() != made.ejected {
                self.in_vain.set(self.in_vain.get() + 1);
                return Err(made);
            }
            std::mem::replace(all, made.all)
        };
        let turn = self.take_turn();
        if self.all().text_serial() != old.text_serial() {
            self.changed();
        }
        Ok((old, turn, made.did))
    }

    /// What a worker has seen of the disks is known to the next one, and to the thread of the windows, though
    /// what it `made` is of no use: unless they were ejected since.
    fn take_seen(self: &Rc<Self>, made: &mut Made) {
        let since = Since {
            ejected: made.ejected,
            ..self.now()
        };
        let mut seen = std::mem::take(&mut made.seen);
        seen.retain(|disk| !self.is_ejected(since, &disk.root));
        if !seen.is_empty() {
            self.change(move |all| {
                for disk in &seen {
                    all.disk_seen(disk);
                }
            });
        }
    }
}

impl Controller {
    /// The labels and tags go with what the job of `report` did, whose end was `heard` of then.
    pub(in super::super) fn labels_follow(&self, report: Arc<JobReport>, heard: SystemTime) {
        self.stickers.queue(Turn::Job { report, heard });
        self.go_on_with_stickers();
    }

    /// Undoes the change of labels or tags with the number `stamp`, or does it `again`, for this window, when
    /// it is the one whose turn it is by the engine's history `order`.
    pub(in super::super) fn turn_stickers(&self, again: bool, order: HistoryOrder, stamp: u64) {
        if self.stickers.user_waits() {
            self.notice(words::stickers_busy());
            return;
        }
        self.stickers.queue(Turn::Step(Asked {
            again,
            order,
            stamp,
            when: SystemTime::now(),
            from: self.id,
        }));
        self.go_on_with_stickers();
    }

    /// Does what this window asks for to the labels and tags that all windows have in common.
    pub(in super::super) fn sticker_work(&self, work: StickerWork) {
        let kept = &self.stickers;
        match work {
            StickerWork::Name(names) => {
                // No item changes with it.
                kept.change(move |all| all.rename_labels(names));
                self.share_stickers();
            }
            StickerWork::Give(asked) => self.give_stickers(asked),
            StickerWork::Everywhere(asked) => self.change_everywhere(asked),
        }
    }

    /// Gives what is `asked` for in its turn. A few items do not wait for what a worker does for a job, which
    /// may have to wait for a disk: it is made again then.
    fn give_stickers(&self, mut asked: Giving) {
        let kept = &self.stickers;
        if let LabelChange::Toggle(label) = asked.change.label
            && !kept.is_read()
        {
            // The window shows none yet, and the user wants one.
            asked.change.label = LabelChange::Give(label);
        }
        let given = Given {
            asked,
            when: SystemTime::now(),
            from: self.id,
        };
        if given.is_much(&kept.all()) {
            kept.queue(Turn::Give(given));
            self.go_on_with_stickers();
        } else {
            self.turn_soon(Turn::Give(given));
        }
    }

    /// Does what is `asked` for to all items that it is about, in its turn.
    fn change_everywhere(&self, asked: Everywhere) {
        let every = Every {
            asked,
            when: SystemTime::now(),
            from: self.id,
        };
        if every.is_much(&self.stickers.all()) {
            self.stickers.queue(Turn::Every(every));
            self.go_on_with_stickers();
        } else {
            self.turn_soon(Turn::Every(every));
        }
    }

    /// Does `turn`, which takes no time, now, unless something else waits that the user asked for before.
    fn turn_soon(&self, turn: Turn) {
        let kept = &self.stickers;
        if kept.is_read() && !kept.user_waits() {
            if let Some(did) = kept.change(move |all| turn.do_to(all)) {
                drop(self.turned(did));
            }
            self.share_stickers();
        } else {
            kept.queue(turn);
            self.go_on_with_stickers();
        }
    }

    /// Does all that waits for its turn, once the file of the labels and tags was read, until a worker has to
    /// do one of them. Every window hears of what came of it.
    pub(super) fn go_on_with_stickers(&self) {
        let kept = &self.stickers;
        while kept.is_read() && !kept.working.get() {
            let Some(turn) = kept.turns.borrow().front().cloned() else {
                break;
            };
            let on_worker = kept.in_vain.get() < MOST_IN_VAIN && turn.takes_long(&kept.all());
            if on_worker && self.turn_on_worker(turn.clone()) {
                break;
            }
            kept.take_turn();
            match turn {
                Turn::Told { since, proved } => kept.learned(since, proved),
                Turn::Gone { since, gone, heard } => self.are_gone(since, gone, heard),
                turn => {
                    if let Some(did) = kept.change(move |all| turn.do_to(all)) {
                        drop(self.turned(did));
                    }
                }
            }
        }
        self.share_stickers();
    }

    /// Has a worker thread do the first turn. `false` when none could start.
    fn turn_on_worker(&self, turn: Turn) -> bool {
        let kept = &self.stickers;
        let (all, ejected) = (kept.all(), kept.ejected.borrow().len());
        let (id, loader, back) = (self.id, self.loader.clone(), kept.back.get());
        let work = move || {
            let of = all.serial();
            let mut next = Stickers::clone(&all);
            let mut seen = Vec::new();
            if let Turn::Job { report, .. } = &turn {
                let places = all.to_ask(report);
                if !places.is_empty() {
                    seen = loader.disks_at(places, &Snapshot(all), DISKS_WITHIN);
                    for disk in &seen {
                        next.disk_seen(disk);
                    }
                }
            }
            let did = turn.do_to(&mut next);
            let made = Box::new(Made {
                all: Arc::new(next),
                of,
                ejected,
                seen,
                did,
            });
            back(id, Box::new(move |c| c.turn_made(made)));
        };
        let worker = std::thread::Builder::new().name("rf-ui-labels".into());
        let started = worker.spawn(work).is_ok();
        kept.working.set(started);
        started
    }

    /// A worker `made` something of the first turn.
    fn turn_made(&self, made: Box<Made>) {
        match self.stickers.take_made(made) {
            Ok((old, turn, did)) => {
                let places = self.turned(did);
                self.go_on_with_stickers();
                // No window has it any more.
                let_go((old, turn, places));
            }
            Err(mut made) => {
                self.stickers.take_seen(&mut made);
                self.go_on_with_stickers();
                let_go(made);
            }
        }
    }

    /// What is still to be done after a turn. The places that it was about and that nobody needs any more.
    fn turned(&self, did: Did) -> Vec<VPath> {
        let kept = &self.stickers;
        match did {
            Did::Followed { followed, heard } => {
                kept.followed.borrow_mut().note(&followed.changed);
                if !followed.to_prove.is_empty() {
                    self.prove_stickers(followed.to_prove);
                }
                if !followed.unsure.is_empty() {
                    self.find_gone(followed.unsure, heard);
                }
                followed.changed
            }
            Did::Turned { asked, turned } => {
                if let Some((had, has)) = turned.as_ref().and_then(|turned| turned.renamed.as_ref())
                {
                    self.lists_follow(had, has);
                }
                with(asked.from, |c| match &turned {
                    Some(turned) => c.update(|state| state.stickers_turned(turned, asked.again)),
                    None => c.notice(words::undo_order()),
                });
                if let Some(Turned { paths, .. }) = turned
                    && !paths.is_empty()
                {
                    self.prove_stickers(paths);
                }
                Vec::new()
            }
            Did::Given { gave, from, places } => {
                if let Some((from, to)) = &gave.renamed {
                    self.lists_follow(from, to);
                }
                // Mostly there is nothing to tell, and a window that shows very many chosen items is not
                // drawn again for nothing. What can be undone is known to it before it offers that.
                if gave.is_to_tell() {
                    self.share_stickers();
                    with(from, |c| c.update(|state| state.stickers_given(&gave)));
                }
                if !places.is_empty() && gave.changed.items > 0 {
                    self.prove_stickers(places);
                }
                Vec::new()
            }
            Did::Nothing => Vec::new(),
        }
    }

    /// The tag `from` is called `to` now: in every window the tabs that list it list the one it is now. After
    /// an undo that left some as they are, which were changed since, they stay.
    fn lists_follow(&self, from: &Tag, to: &Tag) {
        let all = self.stickers.all();
        if from != to && all.count(&Wears::Tag(from.clone())) > 0 {
            return;
        }
        let first = std::cell::Cell::new(true);
        self.each_window(|c| {
            // What the windows have in common goes along with the first of them.
            let other = !first.take();
            c.update(|state| state.tag_follows(Arc::clone(&all), from, to, other));
            c.redraw_jobs(false);
        });
    }

    /// Has a worker look which of the items at `unsure` are gone, which a job was to delete whose end was
    /// `heard` of then, and did not delete all of.
    fn find_gone(&self, unsure: Vec<VPath>, heard: SystemTime) {
        let kept = &self.stickers;
        let (id, since, back) = (self.id, kept.now(), kept.back.get());
        let tell = move |gone| {
            let taken: Posted = Box::new(move |c| {
                let gone = Turn::Gone { since, gone, heard };
                c.stickers.turns.borrow_mut().push_back(gone);
                c.go_on_with_stickers();
            });
            back(id, taken);
        };
        self.loader.find_gone(unsure, Snapshot(kept.all()), tell);
    }

    /// The items at `gone` are not there, see [`Turn::Gone`]. While a job runs they may be where that has taken
    /// them, which it tells as it ends: they are looked for again then.
    fn are_gone(&self, since: Since, gone: Vec<VPath>, heard: SystemTime) {
        if self.has_jobs() {
            self.stickers.unsure.borrow_mut().push((gone, heard));
        } else {
            self.stickers.are_gone(since, gone, heard);
        }
    }

    /// Looks for what a job may have taken away, now that none runs any more.
    pub(in super::super) fn look_for_gone(&self) {
        if self.stickers.unsure.borrow().is_empty() || self.has_jobs() {
            return;
        }
        for (unsure, heard) in self.stickers.unsure.take() {
            self.find_gone(unsure, heard);
        }
    }

    /// Whether a job has not ended, as far as the window knows: every window knows of all.
    fn has_jobs(&self) -> bool {
        let state = self.state.borrow();
        state.as_ref().is_none_or(|state| state.active_jobs() > 0)
    }

    /// What the `state` of a window that opens knows of the labels and tags from the start.
    pub(in super::super) fn start_stickers(&self, state: &mut AppState) {
        // The places come later, and with them the labels.
        drop(state.set_stickers(self.stickers.all()));
        state.set_stickers_wait(self.stickers.user_waits());
    }

    /// Every window hears how the labels and tags are now.
    pub(in super::super) fn share_stickers(&self) {
        let (all, wait) = (self.stickers.all(), self.stickers.user_waits());
        self.each_window(|c| c.take_stickers(&all, wait));
    }

    /// They are `all` in this window, and what the user wants done to them may have to `wait`.
    fn take_stickers(&self, all: &Arc<Stickers>, wait: bool) {
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.set_stickers_wait(wait);
        }
        let state = self.state.borrow();
        let knows = |state: &AppState| state.stickers().serial() == all.serial();
        if state.as_ref().is_none_or(knows) {
            return;
        }
        drop(state);
        // The rows show what they wear now, and a filter by that finds others.
        self.update(|state| state.set_stickers(Arc::clone(all)));
        // What can be undone may be something else.
        self.redraw_jobs(false);
    }

    /// What an undo is called now, when it is of labels or tags.
    pub(in super::super) fn undoes(&self) -> Option<Said> {
        self.state.borrow().as_ref()?.undoes()
    }
}

impl KeptStickers {
    /// A worker that knew `since` as it was asked found that the items at `gone` are not there, which a job was
    /// to delete whose end was `heard` of then.
    fn are_gone(self: &Rc<Self>, since: Since, mut gone: Vec<VPath>, heard: SystemTime) {
        let followed = self.followed.borrow();
        gone.retain(|path| {
            let is_touched = followed.touched(since.followed, std::iter::once(path));
            !is_touched && !self.is_ejected(since, path)
        });
        drop(followed);
        self.change(move |all| all.forget(&gone, heard));
    }
}

/// Lets go of `what` on a thread of its own: for very many items that takes longer than a window can wait.
fn let_go(what: impl Send + 'static) {
    let worker = std::thread::Builder::new().name("rf-ui-labels".into());
    // Without one it is done here.
    let _ = worker.spawn(move || drop(what));
}

/// The way back from a worker: to the window that asked, or to the one that was active last when that is gone.
/// All windows have the labels and tags in common.
pub(super) fn to_the_windows(id: WindowId, work: Posted) {
    windows::post_or_active(id, work);
}

#[cfg(test)]
mod tests;
