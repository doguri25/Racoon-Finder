//! Giving many items new names at once (REN-05), and giving names back. Nothing but names changes, and
//! none ever takes the place of another item: a name that is taken by an item that keeps it fails with
//! `AlreadyExists`, and both items stay as they are.
//!
//! A name may be that of another item of the job, which gets another one:
//!
//! - In a row (`a` to `b`, `b` to `c`) the last item goes first, so that each gets a free name.
//! - Names that go round (`a` to `b`, `b` to `a`) are a [`Ring`]: one of the items steps aside under a
//!   name of the app, the others get theirs from the last to the first, and then it gets its own.
//!
//! What is in a folder is renamed before the folder, so that the paths of the job hold until their turn.
//!
//! No item may stay under a name of the app. The journal has each ring before its first item steps
//! aside, and once more when the names go on being given. So a folder tells how far a ring is: in the
//! middle of one a single name is free, and where that is says what has its name already
//! ([`settle`]). With no item aside the ring is as it was when it was not to go on yet, and else it is
//! done. A ring that cannot be finished is taken back, all of it. Where someone took items of it away
//! meanwhile, more names are free, and what cannot be told keeps the name it has: none gets one that it
//! was not to have.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io;
use std::iter::successors;
use std::ops::ControlFlow::{self, Break, Continue};
use std::thread;
use std::time::Duration;

use rf_core::{EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{NameFolding, Provider, RenameMode, Vfs, fold_name};

use super::simple::{ERRORS, name_issue};
use super::{At, Attempt, Ctx, Failed, Stopped};
use crate::journal::Record;
use crate::naming::{MAX_NUMBERED, aside_name, numbered_name};
use crate::preflight::FsKind;
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{NewName, Ring};
use crate::undo::{MovedItem, UndoRecord};

/// The names that a job has given, each by the path its item had before.
pub(super) type Given = HashMap<VPath, OsString>;

/// How often it is waited, for all the rings that are finished or taken back in one go, for something that
/// holds one of their items for a moment, and how long each time.
const WAITS: u32 = 4;
const TRY_AGAIN: Duration = Duration::from_millis(100);

/// Gives `items` their new names. `before` has the rings of the runs of this job that were cut off, and
/// is `None` when there was none: what they did is found again, and is in the record too.
///
/// The outputs are where the items are in the end, in the order of `items`, and the record that undoes
/// the job is [`UndoRecord::RenamedMany`], also after a cancel. A cancel leaves the names that are given,
/// and takes back the rings that are not done.
pub(crate) fn run_rename_many(ctx: &mut Ctx<'_>, items: &[NewName], before: Option<&[Ring]>) {
    let others = |item: &&NewName| item.path.file_name() != Some(OsStr::new(&item.name));
    let wanted = items.iter().filter(others).cloned().collect();
    let names = Names::give(ctx, wanted, before, true);
    let there = items.iter().filter(|item| !names.gone.contains(&item.path));
    let ends = there.map(|item| now_at(&item.path, &names.given));
    ctx.report.outputs.extend(ends);
    names.record(ctx);
}

/// Gives back the names that a job has changed. One that was cut off goes on as a job of its own
/// (`IncompleteJob::rest`).
///
/// What cannot get its old name back keeps the new one, and what is in it is still looked for there.
/// The record gives the names forth again.
pub(super) fn undo(ctx: &mut Ctx<'_>, items: &[MovedItem]) {
    Names::give(ctx, taken_back(items), None, false).record(ctx);
}

/// What takes back `items`, each of which has its name in the folder it was in before any of them got one.
pub(crate) fn taken_back(items: &[MovedItem]) -> Vec<NewName> {
    let given: Given = items
        .iter()
        .filter_map(|item| Some((item.from.clone(), item.to.file_name()?.to_owned())))
        .collect();
    let back = |item: &MovedItem| {
        Some(NewName {
            path: in_folder_now(&item.to, &given),
            name: item.from.file_name()?.to_str()?.to_owned(),
        })
    };
    items.iter().rev().filter_map(back).collect()
}

/// The items of one folder.
struct Group {
    /// As the job calls it.
    folder: VPath,
    /// Where it is now.
    at: VPath,
    depth: usize,
    folding: NameFolding,
    /// Those that are not done, by their numbers.
    items: Vec<usize>,
}

/// An item that is there, and what it is to become, where its folder is now.
struct Way {
    from: VPath,
    to: VPath,
    is_dir: bool,
}

/// A ring under way.
struct Turn {
    ring: Ring,
    /// Its items, as `ring.names` has them.
    items: Vec<usize>,
    /// What the first is called meanwhile.
    aside: VPath,
    /// The first of `items` after the one aside that has its new name, with all that come after it.
    reached: Option<usize>,
}

/// Items one of which is to get the name of the one before it.
struct Row {
    items: Vec<usize>,
    /// Whether the name that the first is to get is that of no item of the job.
    ends: bool,
}

/// What a job gives, and what it has given.
#[derive(Default)]
struct Names {
    items: Vec<NewName>,
    /// Those of `items` that are there; those that are done have none.
    ways: Vec<Option<Way>>,
    given: Given,
    /// In the order it was done.
    done: Vec<MovedItem>,
    /// The folders that this run gave names, by the paths they had right before.
    folders: Given,
    /// The items that are not there.
    gone: HashSet<VPath>,
    /// How many items stepped aside.
    asides: u64,
}

impl Names {
    /// Gives `items` their names, see [`run_rename_many`]. With `check` a name that the file system or
    /// the system cannot take is refused.
    fn give(ctx: &mut Ctx<'_>, items: Vec<NewName>, before: Option<&[Ring]>, check: bool) -> Names {
        let mut names = Names {
            ways: items.iter().map(|_| None).collect(),
            items,
            ..Names::default()
        };
        // Those the ways of which end early are told by the report.
        let _ = names.carry_out(ctx, before, check);
        // A folder has got its name after what is in it: that is somewhere else now.
        for failure in &mut ctx.report.failures {
            for path in [&mut failure.source, &mut failure.target]
                .into_iter()
                .flatten()
            {
                *path = in_folder_now(path, &names.folders);
            }
        }
        names
    }

    fn record(self, ctx: &mut Ctx<'_>) {
        if !self.done.is_empty() {
            ctx.report.undo = Some(UndoRecord::RenamedMany { items: self.done });
        }
    }

    fn carry_out(
        &mut self,
        ctx: &mut Ctx<'_>,
        before: Option<&[Ring]>,
        check: bool,
    ) -> ControlFlow<()> {
        let (mut groups, again) = self.by_folder();
        for item in again {
            let path = self.items[item].path.clone();
            self.miss(ctx, item, &path.parent().unwrap_or(path));
        }
        let mut totals = Totals::default();
        if let Some(rings) = before {
            for group in groups.iter_mut().rev() {
                self.look_back(ctx, group, rings)?;
            }
            for item in &self.done {
                let is_dir = is_dir_at(ctx, &now_at(&item.from, &self.given));
                count(&mut totals, is_dir);
                ctx.report.skipped += 1;
            }
        }
        for group in &mut groups {
            self.plan(ctx, group, check, &mut totals)?;
        }
        if let Some(journal) = ctx.env.journal.filter(|_| !self.gone.is_empty()) {
            // Others get their names then, and a run that goes on could take one of them for it. The
            // journal's own error handler has the failure.
            let _ = journal.append_durable(Record::Gone {
                job: ctx.id,
                items: self.gone.iter().cloned().collect(),
            });
        }
        ctx.planned(totals);
        for level in groups.chunk_by(|one, next| one.depth == next.depth) {
            let mut turns = VecDeque::new();
            let mut rows = Vec::new();
            for group in level {
                let (rings, others) = self.arrange(group);
                turns.extend(
                    rings
                        .into_iter()
                        .filter_map(|ring| self.turn(ctx, group, ring)),
                );
                rows.extend(others.into_iter().flat_map(|row| row.items));
            }
            if !turns.is_empty() {
                self.go_round(ctx, turns)?;
            }
            for item in rows {
                let Some(Way { from, to, .. }) = &self.ways[item] else {
                    continue;
                };
                match rename(ctx, from, to) {
                    Attempt::Done(()) => self.note(ctx, item),
                    Attempt::Skipped => {}
                    Attempt::Stop => return Break(()),
                }
            }
        }
        Continue(())
    }

    /// The items by their folders, the deepest first, and those that are there twice: the first counts, and
    /// then nobody has that name any more.
    fn by_folder(&self) -> (Vec<Group>, Vec<usize>) {
        let mut seen = HashSet::with_capacity(self.items.len());
        let mut again = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        let mut known: HashMap<VPath, usize> = HashMap::new();
        for (number, item) in self.items.iter().enumerate() {
            let Some(folder) = item.path.parent() else {
                continue;
            };
            if !seen.insert(&item.path) {
                again.push(number);
                continue;
            }
            let at = *known.entry(folder).or_insert_with_key(|folder| {
                groups.push(Group {
                    folder: folder.clone(),
                    at: folder.clone(),
                    depth: depth(folder),
                    folding: NameFolding::Exact,
                    items: Vec::new(),
                });
                groups.len() - 1
            });
            groups[at].items.push(number);
        }
        groups.sort_by_key(|group| Reverse(group.depth));
        (groups, again)
    }

    /// The item number `item` is not in `folder`, where its folder is now: what has its name there, if
    /// anything, is another.
    fn miss(&self, ctx: &mut Ctx<'_>, item: usize, folder: &VPath) {
        let NewName { path, name } = &self.items[item];
        let from = path.file_name().and_then(|name| folder.join(name).ok());
        let from = from.unwrap_or_else(|| path.clone());
        let gone = io::Error::from(io::ErrorKind::NotFound);
        let failed = Failed::new(Stage::Plan, Error::io("stat", from.clone(), gone));
        let failure = failed.record(Some(&from), folder.join(name).ok().as_ref());
        ctx.report.failures.push(failure);
    }

    /// Finds what the runs before this one did in the folder of `group`, `rings` among it, and takes it
    /// out of the group.
    fn look_back(
        &mut self,
        ctx: &mut Ctx<'_>,
        group: &mut Group,
        rings: &[Ring],
    ) -> ControlFlow<()> {
        group.at = now_at(&group.folder, &self.given);
        let failures = ctx.report.failures.len();
        let there = ctx.attempt(ERRORS, Some(&group.at), None, |ctx| {
            ctx.check().at(Stage::Plan)?;
            let provider = ctx.provider(&group.at).at(Stage::Plan)?;
            provider.stat(&group.at).at(Stage::Plan)?;
            Ok(provider)
        });
        let provider = match there {
            Attempt::Done(provider) => provider,
            Attempt::Skipped => {
                ctx.report.failures.truncate(failures);
                let mut unseen = false;
                for ring in rings.iter().filter(|ring| ring.folder == group.folder) {
                    // Nobody can tell whether its first item is aside.
                    let gone = io::Error::from(io::ErrorKind::NotFound);
                    let failed = left_aside(Error::io("stat", group.at.clone(), gone));
                    let (aside, back) = ends(ring, &group.at);
                    let failure = failed.record(aside.as_ref(), back.as_ref());
                    ctx.report.failures.push(failure);
                    unseen = true;
                }
                if unseen {
                    ctx.stop(Stopped::Aborted);
                    return Break(());
                }
                // Each of the items says so.
                return Continue(());
            }
            Attempt::Stop => return Break(()),
        };
        let is_there = |name: &OsStr| {
            let entry = group.at.join(name).map(|path| provider.stat(&path));
            // One that cannot be looked at is there.
            !matches!(entry, Ok(Err(error)) if error.kind() == ErrorKind::NotFound)
        };
        let mut done = Vec::new();
        // Those of them that get their names only now.
        let mut now = HashSet::new();
        // Those that someone took away.
        let mut lost = Vec::new();
        let numbers: HashMap<_, _> = group
            .items
            .iter()
            .filter_map(|item| Some((self.items[*item].path.file_name()?, *item)))
            .collect();
        let mut waits = WAITS;
        for ring in rings.iter().filter(|ring| ring.folder == group.folder) {
            let ring = Ring {
                at: group.at.clone(),
                ..ring.clone()
            };
            let had = had_names(&*provider, &ring);
            if settle_in_turn(ctx, &ring, &mut None, &mut waits).is_err() {
                ctx.stop(Stopped::Aborted);
                return Break(());
            }
            for (at, (old, new)) in ring.names.iter().enumerate().rev() {
                if let Some(item) = numbers.get(OsStr::new(old)).filter(|_| ring.forth) {
                    if at < had {
                        now.insert(*item);
                    }
                    let ends = if is_there(OsStr::new(new)) {
                        &mut done
                    } else {
                        &mut lost
                    };
                    ends.push(*item);
                }
            }
        }
        let round: HashSet<_> = done.iter().chain(&lost).copied().collect();
        group.items.retain(|item| !round.contains(item));
        group.folding = folding(&*provider, &group.at);
        let (_, rows) = self.arrange(group);
        for row in rows.iter().filter(|row| row.ends) {
            let old = |item: &usize| self.items[*item].path.file_name().is_none_or(is_there);
            let free = |at: &usize| !old(&row.items[*at]);
            // From the end on each has its name, down to the one whose old name nobody has got yet.
            let mut reached = 0;
            if is_there(OsStr::new(&self.items[row.items[0]].name)) {
                let Some(last) = (0..row.items.len()).find(free) else {
                    continue;
                };
                reached = last + 1;
                done.extend(&row.items[..reached]);
            }
            // With another name free someone took an item away, and it is not known which of those up to
            // that has which name. The others still have their old ones.
            if let Some(first) = (reached..row.items.len()).rfind(free) {
                lost.extend(&row.items[reached..=first]);
            }
        }
        let all: HashSet<_> = done.iter().chain(&lost).copied().collect();
        group.items.retain(|item| !all.contains(item));
        for item in lost {
            self.miss(ctx, item, &group.at);
            self.gone.insert(self.items[item].path.clone());
        }
        for item in done {
            if !now.contains(&item) {
                let path = self.items[item].path.clone();
                ctx.report.done_before.push(path);
            }
            self.give_name(item);
        }
        Continue(())
    }

    /// Looks at the items of `group`, counts them, and leaves out those that cannot have their names.
    fn plan(
        &mut self,
        ctx: &mut Ctx<'_>,
        group: &mut Group,
        check: bool,
        totals: &mut Totals,
    ) -> ControlFlow<()> {
        let provider = ctx.provider(&group.at);
        let fs = provider.map_or(FsKind::Other, |provider| {
            FsKind::from_fs_name(provider.fs_name(&group.at).as_deref())
        });
        group.folding = fs.folding();
        let mut there = Vec::with_capacity(group.items.len());
        for item in std::mem::take(&mut group.items) {
            let NewName { path, name } = &self.items[item];
            let from = path.file_name().and_then(|name| group.at.join(name).ok());
            let from = from.unwrap_or_else(|| path.clone());
            let to = group.at.join(name);
            let looked = ctx.attempt(ERRORS, Some(&from), to.as_ref().ok(), |ctx| {
                ctx.check().at(Stage::Plan)?;
                if from.holder().is_some() {
                    let error = format!("{from} is in an archive; its name is left");
                    return Err(Failed::new(Stage::Plan, Error::Unsupported(error)));
                }
                let provider = ctx.provider(&from).at(Stage::Plan)?;
                let entry = provider.stat(&from).at(Stage::Plan)?;
                let to = group.at.join(name).map_err(Error::from).at(Stage::Rename)?;
                let os = ctx.env.naming_os;
                match check
                    .then(|| name_issue(OsStr::new(name), &to, fs, os))
                    .flatten()
                {
                    Some(issue) => Err(Failed::issue(Stage::Rename, issue)),
                    None => Ok((entry, to)),
                }
            });
            match looked {
                Attempt::Done((entry, to)) => {
                    let is_dir = entry.kind == EntryKind::Dir;
                    count(totals, is_dir);
                    self.ways[item] = Some(Way { from, to, is_dir });
                    there.push(item);
                }
                Attempt::Skipped => {
                    let failure = ctx.report.failures.last();
                    if failure.is_some_and(|failure| failure.stage == Stage::Plan) {
                        self.gone.insert(path.clone());
                    }
                }
                Attempt::Stop => return Break(()),
            }
        }
        group.items = there;
        Continue(())
    }

    /// The rings among the items of `group`, each item followed by the one whose name it is to get, and
    /// the others in rows, in an order in which each finds its name free.
    fn arrange(&self, group: &Group) -> (Vec<Vec<usize>>, Vec<Row>) {
        let next = self.next(group);
        let count = group.items.len();
        let mut before: Vec<Option<usize>> = vec![None; count];
        for (at, next) in next.iter().enumerate() {
            if let Some(next) = next {
                before[*next].get_or_insert(at);
            }
        }
        let numbers = |places: Vec<usize>| places.iter().map(|at| group.items[*at]).collect();
        let mut seen = vec![false; count];
        let (mut rings, mut rows) = (Vec::new(), Vec::new());
        for end in (0..count).filter(|at| next[*at].is_none()) {
            let row: Vec<_> = successors(Some(end), |at| before[*at]).collect();
            for at in &row {
                seen[*at] = true;
            }
            rows.push(Row {
                items: numbers(row),
                ends: true,
            });
        }
        // What is left goes round, or wants a name that another item gets.
        let mut way_of: Vec<Option<usize>> = vec![None; count];
        for first in 0..count {
            let mut way = Vec::new();
            let mut at = Some(first);
            while let Some(here) = at.filter(|at| !seen[*at] && way_of[*at].is_none()) {
                way_of[here] = Some(first);
                way.push(here);
                at = next[here];
            }
            let begins = at.and_then(|at| way.iter().position(|here| *here == at));
            if let Some(begins) = begins {
                let ring = way.split_off(begins);
                for at in &ring {
                    seen[*at] = true;
                }
                rings.push(numbers(ring));
            }
        }
        for at in (0..count).filter(|at| !seen[*at]) {
            rows.push(Row {
                items: vec![group.items[at]],
                ends: false,
            });
        }
        (rings, rows)
    }

    /// For each item of `group` the place there of the one whose name it is to get, if any.
    fn next(&self, group: &Group) -> Vec<Option<usize>> {
        let mut exact = HashMap::with_capacity(group.items.len());
        let mut folded = HashMap::new();
        for (at, item) in group.items.iter().enumerate() {
            let name = self.items[*item].path.file_name().unwrap_or_default();
            exact.entry(name).or_insert(at);
            if group.folding != NameFolding::Exact {
                folded.entry(fold_name(name, group.folding)).or_insert(at);
            }
        }
        let next = |(at, item): (usize, &usize)| {
            let name = OsStr::new(&self.items[*item].name);
            let next = exact.get(name).copied();
            let next = next.or_else(|| folded.get(&fold_name(name, group.folding)).copied());
            // Not when only the letters of its own name change.
            next.filter(|next| *next != at)
        };
        group.items.iter().enumerate().map(next).collect()
    }

    /// The ring of `items` in the folder of `group`.
    fn turn(&mut self, ctx: &Ctx<'_>, group: &Group, items: Vec<usize>) -> Option<Turn> {
        let aside = aside_name(ctx.id, self.asides);
        self.asides += 1;
        let names = items.iter().map(|item| {
            let NewName { path, name } = &self.items[*item];
            Some((path.file_name()?.to_str()?.to_owned(), name.clone()))
        });
        Some(Turn {
            ring: Ring {
                folder: group.folder.clone(),
                at: group.at.clone(),
                names: names.collect::<Option<_>>()?,
                aside: aside.clone(),
                forth: false,
            },
            aside: group.at.join(aside).ok()?,
            reached: Some(items.len()),
            items,
        })
    }

    /// Gives the names of `turns`, the rings of folders of one depth.
    fn go_round(&mut self, ctx: &mut Ctx<'_>, turns: VecDeque<Turn>) -> ControlFlow<()> {
        note_rings(ctx, &turns);
        let mut folders: Vec<VPath> = turns.iter().map(|turn| turn.ring.at.clone()).collect();
        folders.dedup();
        let mut out = VecDeque::with_capacity(turns.len());
        for turn in turns {
            let Some(from) = self.ways[turn.items[0]].as_ref().map(|way| &way.from) else {
                continue;
            };
            match step(ctx, from, &turn.aside, true) {
                Attempt::Done(()) => out.push_back(turn),
                Attempt::Skipped => self.refuse(ctx, &turn, 0),
                Attempt::Stop => {
                    self.take_back(ctx, out)?;
                    return Break(());
                }
            }
        }
        if out.is_empty() {
            return Continue(());
        }
        // The disk must have them aside before the journal says that they are.
        flush(ctx, &folders);
        for turn in &mut out {
            turn.ring.forth = true;
        }
        note_rings(ctx, &out);
        while let Some(mut turn) = out.pop_front() {
            match self.finish(ctx, &mut turn) {
                Ok(()) => {
                    for item in turn.items.iter().rev() {
                        self.note(ctx, *item);
                    }
                }
                Err(Some(failed)) => {
                    self.refuse(ctx, &turn, failed);
                    if self.take_back(ctx, VecDeque::from([turn])).is_break() {
                        // Nothing more is done, and none of the others is to stay aside for that.
                        let _ = self.take_back(ctx, out);
                        return Break(());
                    }
                }
                Err(None) => {
                    out.push_front(turn);
                    self.take_back(ctx, out)?;
                    return Break(());
                }
            }
        }
        // The journal may say soon that the job is done.
        flush(ctx, &folders);
        Continue(())
    }

    /// Gives the names of `turn`, whose first item is aside. Fails with the item that did not get its name,
    /// or with `None` once the job is cancelled.
    fn finish(&self, ctx: &mut Ctx<'_>, turn: &mut Turn) -> Result<(), Option<usize>> {
        for at in (0..turn.items.len()).rev() {
            let Some(Way { from, to, .. }) = &self.ways[turn.items[at]] else {
                return Err(Some(at));
            };
            let from = if at == 0 { &turn.aside } else { from };
            match step(ctx, from, to, true) {
                Attempt::Done(()) => turn.reached = Some(at),
                Attempt::Skipped => return Err(Some(at)),
                Attempt::Stop => return Err(None),
            }
        }
        Ok(())
    }

    /// The items of `turn` keep their names, for the one at `failed` could not get its own: that is told
    /// already.
    fn refuse(&self, ctx: &mut Ctx<'_>, turn: &Turn, failed: usize) {
        for (at, item) in turn.items.iter().enumerate() {
            let Some(Way { from, to, .. }) = &self.ways[*item] else {
                continue;
            };
            if at != failed {
                let taken = io::Error::from(io::ErrorKind::AlreadyExists);
                let error = Error::io("rename", to.clone(), taken);
                let failure = Failed::new(Stage::Rename, error).record(Some(from), Some(to));
                ctx.report.failures.push(failure);
            }
        }
        // The one aside is told by the names it has and is to have, or trying again would give it that
        // of the app.
        if failed == 0
            && let Some(Way { from, to, .. }) = &self.ways[turn.items[0]]
        {
            let aside = Some(&turn.aside);
            for failure in &mut ctx.report.failures {
                if failure.source.as_ref() == aside || failure.target.as_ref() == aside {
                    failure.source = Some(from.clone());
                    failure.target = Some(to.clone());
                }
            }
        }
    }

    /// Gives the items of `turns` their old names back. `Break` when one stays aside: nothing more is done
    /// then.
    fn take_back(&mut self, ctx: &mut Ctx<'_>, mut turns: VecDeque<Turn>) -> ControlFlow<()> {
        if turns.iter().any(|turn| turn.ring.forth) {
            for turn in &mut turns {
                turn.ring.forth = false;
            }
            note_rings(ctx, &turns);
        }
        let mut flow = Continue(());
        let mut waits = WAITS;
        for mut turn in turns {
            if settle_in_turn(ctx, &turn.ring, &mut turn.reached, &mut waits).is_err() {
                self.stays_aside(ctx, &turn);
                flow = Break(());
            }
        }
        flow
    }

    /// The first item of `turn` stays under the name of the app, and what the others are called is not sure:
    /// the record has it as it is, as far as that can be told, so that an undo gives them their names back.
    fn stays_aside(&mut self, ctx: &mut Ctx<'_>, turn: &Turn) {
        ctx.stop(Stopped::Aborted);
        let ring = &turn.ring;
        // That is told of it, and nothing else.
        let first = self.ways[turn.items[0]].as_ref().map(|way| &way.from);
        let told = &mut ctx.report.failures;
        told.retain(|failure| failure.source.as_ref() != first);
        let provider = ctx.provider(&ring.at);
        let reached = provider.and_then(|provider| how_far(&*provider, ring, turn.reached));
        let reached = reached.ok().flatten().or(turn.reached);
        let reached = reached.unwrap_or(turn.items.len());
        for item in turn.items.iter().skip(reached.max(1)).rev() {
            self.give_name(*item);
        }
        let from = self.items[turn.items[0]].path.clone();
        if let Some(to) = from
            .parent()
            .and_then(|folder| folder.join(&ring.aside).ok())
        {
            self.given.insert(from.clone(), OsString::from(&ring.aside));
            self.done.push(MovedItem { from, to });
        }
    }

    /// The item number `item` has its new name.
    fn note(&mut self, ctx: &mut Ctx<'_>, item: usize) {
        if let Some(Way { from, is_dir, .. }) = self.ways[item].take() {
            if is_dir {
                let name = OsString::from(&self.items[item].name);
                self.folders.insert(from, name);
            }
            ctx.item_done(!is_dir, is_dir);
        }
        self.give_name(item);
    }

    fn give_name(&mut self, item: usize) {
        let NewName { path, name } = &self.items[item];
        if let Some(to) = path.parent().and_then(|folder| folder.join(name).ok()) {
            self.given.insert(path.clone(), OsString::from(name));
            self.done.push(MovedItem {
                from: path.clone(),
                to,
            });
        }
    }
}

/// Notes the rings of `turns` in the journal, and waits until that is written.
fn note_rings(ctx: &Ctx<'_>, turns: &VecDeque<Turn>) {
    if let Some(journal) = ctx.env.journal {
        let rings = turns.iter().map(|turn| turn.ring.clone()).collect();
        // The journal's own error handler has the failure.
        let _ = journal.append_durable(Record::Rings { job: ctx.id, rings });
    }
}

/// Has the disk keep the names of `folders` as they are now, where it can.
pub(super) fn flush<'a>(ctx: &Ctx<'_>, folders: impl IntoIterator<Item = &'a VPath>) {
    for folder in folders {
        if let Ok(provider) = ctx.provider(folder) {
            let _ = provider.sync_dir(folder);
        }
    }
}

/// One step of a job: `from` is called `to`, which is never replaced.
pub(super) fn rename(ctx: &mut Ctx<'_>, from: &VPath, to: &VPath) -> Attempt<()> {
    step(ctx, from, to, false)
}

/// [`rename`], which does not wait while the job is paused when it is `in_ring`: the items of one do not
/// stay so for long.
fn step(ctx: &mut Ctx<'_>, from: &VPath, to: &VPath, in_ring: bool) -> Attempt<()> {
    let mut tried = false;
    ctx.attempt(ERRORS, Some(from), Some(to), |ctx| {
        if in_ring {
            ctx.check_cancelled().at(Stage::Rename)?;
        } else {
            ctx.check().at(Stage::Rename)?;
        }
        let provider = ctx.provider(from).at(Stage::Rename)?;
        ctx.working_on(from);
        let renamed = provider.rename(from, to, RenameMode::NoReplace);
        // The connection may have been lost with only the answer missing.
        let again = std::mem::replace(&mut tried, true);
        match renamed {
            Err(error) if again && error.kind() == ErrorKind::NotFound => {
                provider.stat(to).map(drop).map_err(|_| error)
            }
            renamed => renamed,
        }
        .at(Stage::Rename)
    })
}

/// Where the first item of `ring`, whose folder is at `at` now, is while it is aside, and where it was.
fn ends(ring: &Ring, at: &VPath) -> (Option<VPath>, Option<VPath>) {
    let first = ring.names.first();
    let back = first.and_then(|(old, _)| at.join(old).ok());
    (at.join(&ring.aside).ok(), back)
}

fn left_aside(error: Error) -> Failed {
    Failed::new(Stage::Rename, error).because(FailureReason::LeftAside)
}

/// [`settle`]s `ring`, trying again as often as `waits` still allows, and waiting for its drive as a step
/// of the job does. When that is not to be, the report says where the item is that stays aside.
fn settle_in_turn(
    ctx: &mut Ctx<'_>,
    ring: &Ring,
    reached: &mut Option<usize>,
    waits: &mut u32,
) -> Result<(), ()> {
    let (aside, back) = ends(ring, &ring.at);
    let settled = ctx.attempt(ERRORS, aside.as_ref(), back.as_ref(), |ctx| {
        let provider = ctx.provider(&ring.at).map_err(left_aside)?;
        loop {
            let Err(error) = settle(&*provider, ring, reached) else {
                return Ok(());
            };
            let gone = ctx.is_gone(&error);
            if gone && matches!(is_there(&*provider, ring, &ring.aside), Ok(false)) {
                // Someone took all of them away, the one aside as well.
                return Ok(());
            }
            if *waits == 0 || error.kind() == ErrorKind::NotFound {
                return Err(left_aside(error));
            }
            *waits -= 1;
            thread::sleep(TRY_AGAIN);
        }
    });
    match settled {
        Attempt::Done(()) => Ok(()),
        Attempt::Skipped => Err(()),
        Attempt::Stop => {
            let failure = left_aside(Error::Cancelled).record(aside.as_ref(), back.as_ref());
            ctx.report.failures.push(failure);
            Err(())
        }
    }
}

/// Sees that no item of `ring` stays aside: it gives the names that are missing, or gives back those that
/// are given, whichever way the ring was going. Nothing is to be done when none is aside, and one that
/// someone took away meanwhile is passed over. `reached` is what the job knows of how far it is
/// ([`Turn::reached`]), if it does.
///
/// Fails with `NotFound` when there is no telling, for nothing of the ring is there: its drive may not be.
pub(crate) fn settle(
    provider: &dyn Provider,
    ring: &Ring,
    reached: &mut Option<usize>,
) -> rf_core::Result<()> {
    let names = &ring.names;
    if !is_there(provider, ring, &ring.aside)? {
        for (old, _) in names {
            if is_there(provider, ring, old)? {
                return Ok(());
            }
        }
        let gone = io::Error::from(io::ErrorKind::NotFound);
        return Err(Error::io("rename", ring.at.clone(), gone));
    }
    let Some(from) = how_far(provider, ring, *reached)? else {
        let taken = io::Error::from(io::ErrorKind::AlreadyExists);
        return Err(Error::io("rename", ring.at.clone(), taken));
    };
    let rename = |from: &str, to: &str| {
        let (from, to) = (ring.at.join(from)?, ring.at.join(to)?);
        provider.rename(&from, &to, RenameMode::NoReplace)
    };
    let mut step = |from: &str, to: &str, now: usize| match rename(from, to) {
        Ok(()) => {
            *reached = Some(now);
            Ok(())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    };
    let (first, first_new) = &names[0];
    if ring.forth {
        for at in (1..from).rev() {
            step(&names[at].0, &names[at].1, at)?;
        }
        rename(&ring.aside, first_new)
    } else {
        for (at, (old, new)) in names.iter().enumerate().skip(from) {
            step(new, old, at + 1)?;
        }
        rename(&ring.aside, first)
    }
}

/// The first item of `ring`, whose first is aside, that has its new name: all after it have theirs too. It
/// is their number when none has. `None` when each of the old names is taken, one of them by another item.
///
/// A single free name says it. With more of them free someone took items away, and it is as the job
/// `knows`. Where that is not known, an item that may have got its name is taken to have it, unless the
/// first name is free on the way back: then none may have any.
fn how_far(
    provider: &dyn Provider,
    ring: &Ring,
    knows: Option<usize>,
) -> rf_core::Result<Option<usize>> {
    let mut free = Vec::new();
    for (at, (old, _)) in ring.names.iter().enumerate() {
        if !is_there(provider, ring, old)? {
            free.push(at);
        }
    }
    let none = ring.names.len();
    Ok(match free[..] {
        [] => None,
        [0] => Some(none),
        [free] => Some(free),
        [first, .., last] => {
            let guess = if first == 0 && !ring.forth {
                none
            } else {
                last
            };
            Some(knows.unwrap_or(guess))
        }
    })
}

/// The first item of `ring` that has its new name before anybody [`settle`]s it: all after it have theirs
/// too. It is their number where that cannot be told.
fn had_names(provider: &dyn Provider, ring: &Ring) -> usize {
    let first = match is_there(provider, ring, &ring.aside) {
        Ok(false) => Some(0),
        Ok(true) => how_far(provider, ring, None).ok().flatten(),
        Err(_) => None,
    };
    first.unwrap_or(ring.names.len())
}

fn is_there(provider: &dyn Provider, ring: &Ring, name: &str) -> rf_core::Result<bool> {
    match provider.stat(&ring.at.join(name)?) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// [`settle`]s the `rings` that a job left when it was cut off, where that can be done now.
pub(crate) fn settle_all(vfs: &Vfs, rings: &[Ring]) {
    for ring in rings {
        if let Ok(provider) = vfs.provider(&ring.at)
            && provider.is_at_hand(&ring.at)
        {
            let _ = settle(&*provider, ring, &mut None);
        }
    }
}

/// [`settle_all`] for a job that is not to run again: an item whose names are both taken gets a numbered
/// one, so that it does not stay under the name of the app. Gives the rings of which one may stay so all the
/// same, for its drive is not there, nobody is connected to its server, or something holds it.
pub(crate) fn let_go(vfs: &Vfs, rings: Vec<Ring>) -> Vec<Ring> {
    let mut waits = WAITS;
    let stays = |ring: &Ring| {
        let provider = vfs.provider(&ring.at);
        !provider.is_ok_and(|provider| {
            provider.is_at_hand(&ring.at) && let_one_go(&*provider, ring, &mut waits)
        })
    };
    rings.into_iter().filter(stays).collect()
}

fn let_one_go(provider: &dyn Provider, ring: &Ring, waits: &mut u32) -> bool {
    loop {
        let Err(error) = settle(provider, ring, &mut None) else {
            return true;
        };
        let stays = matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound);
        if stays || *waits == 0 {
            break;
        }
        *waits -= 1;
        thread::sleep(TRY_AGAIN);
    }
    let (Some(aside), Some((old, _))) = (ends(ring, &ring.at).0, ring.names.first()) else {
        return false;
    };
    let Ok(entry) = provider.stat(&aside) else {
        return false;
    };
    let is_dir = entry.kind == EntryKind::Dir;
    for number in 2..=MAX_NUMBERED {
        let name = numbered_name(OsStr::new(old), number, is_dir, rf_core::Os::CURRENT);
        let Ok(to) = ring.at.join(name) else {
            return false;
        };
        match provider.rename(&aside, &to, RenameMode::NoReplace) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            renamed => return renamed.is_ok(),
        }
    }
    false
}

/// How the file system of `folder` tells names apart.
fn folding(provider: &dyn Provider, folder: &VPath) -> NameFolding {
    FsKind::from_fs_name(provider.fs_name(folder).as_deref()).folding()
}

/// How many folders `path` is below.
pub(super) fn depth(path: &VPath) -> usize {
    successors(path.parent(), VPath::parent).count()
}

/// Where the item is that was at `path` before the names of `given` were given.
pub(super) fn now_at(path: &VPath, given: &Given) -> VPath {
    let now = in_folder_now(path, given);
    let renamed = given
        .get(path)
        .and_then(|name| now.parent()?.join(name).ok());
    renamed.unwrap_or(now)
}

/// `path` in the folder it was in, where that is now that the names of `given` are given.
fn in_folder_now(path: &VPath, given: &Given) -> VPath {
    let moved = || {
        let parent = path.parent()?;
        // Nothing above most has got another name.
        if !successors(path.parent(), VPath::parent).any(|folder| given.contains_key(&folder)) {
            return None;
        }
        now_at(&parent, given).join(path.file_name()?).ok()
    };
    moved().unwrap_or_else(|| path.clone())
}

/// Whether the item at `path`, if any, is a folder; `false` when it cannot be told.
fn is_dir_at(ctx: &Ctx<'_>, path: &VPath) -> bool {
    let entry = ctx.provider(path).and_then(|provider| provider.stat(path));
    entry.is_ok_and(|entry| entry.kind == EntryKind::Dir)
}

/// Counts one folder (`is_dir`) or one file in `totals`.
pub(super) fn count(totals: &mut Totals, is_dir: bool) {
    if is_dir {
        totals.dirs += 1;
    } else {
        totals.files += 1;
    }
}
