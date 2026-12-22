//! What a move has copied and is still to take from where it was: the items of an archive, which go
//! all at once, and what went into one, which goes when that is in its place.

use std::collections::BTreeSet;

use rf_core::{Entry, EntryKind, ErrorKind, VPath};

use super::Log;
use crate::exec::pack::FINDER_FILE;
use crate::exec::{
    At, Attempt, Ctx, Failed, Parent, Stopped, Walking, check_parent, repack, restat,
};
use crate::report::Stage;
use crate::spec::ErrorPolicy;
use crate::undo::{CreatedItem, MovedItem};

/// An item that is at its target now, and where it was.
#[derive(Debug)]
pub(super) struct Carried {
    pub(super) from: VPath,
    /// What it was when it was read.
    pub(super) entry: Entry,
    pub(super) to: VPath,
    /// Whether it is new at its target. A folder that is not was merged into, and a file that is not
    /// has replaced another.
    pub(super) made: bool,
    /// The place in the list of the folder it was in, when that folder was carried too.
    pub(super) folder: Option<usize>,
    /// For a folder, how many items were in it.
    pub(super) held: usize,
}

/// The items a move has carried, a folder before what was in it.
#[derive(Debug, Default)]
pub(super) struct Load {
    pub(super) items: Vec<Carried>,
    /// The folder that is being carried.
    inside: Option<usize>,
}

/// How far the items of a load are.
struct Fate {
    /// Each with everything in it: only such an item goes from where it was.
    whole: Vec<bool>,
    gone: Vec<bool>,
}

impl Load {
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Notes `from` at its target `to`, and gives its place in the list. `folder` is the place of the
    /// folder it was in, and `held` how many items it had itself.
    pub(super) fn add(
        &mut self,
        from: &VPath,
        entry: &Entry,
        to: &VPath,
        made: bool,
        folder: Option<usize>,
        held: usize,
    ) -> usize {
        self.items.push(Carried {
            from: from.clone(),
            entry: entry.clone(),
            to: to.clone(),
            made,
            folder,
            held,
        });
        self.items.len() - 1
    }

    /// Notes the file or link `from` at its target.
    pub(super) fn file(&mut self, from: &VPath, entry: &Entry, to: &VPath, made: bool) {
        self.add(from, entry, to, made, self.inside, 0);
    }

    /// Notes the folder `from`, which had `held` items: what is noted from here on was in it, until
    /// [`leave`](Self::leave) gets what this gives.
    pub(super) fn enter(
        &mut self,
        from: &VPath,
        entry: &Entry,
        to: &VPath,
        made: bool,
        held: usize,
    ) -> Option<usize> {
        let outer = self.inside;
        self.inside = Some(self.add(from, entry, to, made, outer, held));
        outer
    }

    pub(super) fn leave(&mut self, outer: Option<usize>) {
        self.inside = outer;
    }

    fn fate(&self) -> Fate {
        let mut whole = vec![true; self.items.len()];
        let mut arrived = vec![0; self.items.len()];
        for (at, item) in self.items.iter().enumerate().rev() {
            whole[at] = arrived[at] == item.held;
            if whole[at]
                && let Some(folder) = item.folder
            {
                arrived[folder] += 1;
            }
        }
        Fate {
            whole,
            gone: vec![false; self.items.len()],
        }
    }

    /// Takes every item that is whole from where it was, and notes in `log` what the move has done
    /// then. What cannot go stays in both places, and the job tells of it.
    pub(super) fn take_away(self, ctx: &mut Ctx<'_>, errors: ErrorPolicy, log: &mut Log) {
        let mut fate = self.fate();
        if ctx.stopped == Stopped::No {
            self.out_of_archives(ctx, errors, &mut fate);
        }
        if ctx.stopped == Stopped::No {
            self.off_disks(ctx, errors, &mut fate);
        }
        self.record(ctx, &fate, log);
    }

    /// Leaves every item in both places, and notes in `log` what was made.
    pub(super) fn leave_all(self, ctx: &mut Ctx<'_>, log: &mut Log) {
        self.record(ctx, &self.fate(), log);
    }

    /// The items of archives, each archive once.
    fn out_of_archives(&self, ctx: &mut Ctx<'_>, errors: ErrorPolicy, fate: &mut Fate) {
        let tops: Vec<usize> = (0..self.items.len())
            .filter(|&at| {
                fate.whole[at]
                    && self.items[at]
                        .folder
                        .is_none_or(|folder| !fate.whole[folder])
            })
            .collect();
        for (file, gone) in repack::by_archive(tops.iter().map(|&at| &self.items[at].from)) {
            let inside = |item: &&Carried| item.from.holder().as_ref() == Some(&file);
            let took = ctx.attempt(errors, None, Some(&file), |ctx| {
                let folders: BTreeSet<VPath> = self
                    .items
                    .iter()
                    .filter(inside)
                    .filter_map(|item| item.to.parent())
                    .filter(|folder| folder.holder().is_none())
                    .collect();
                for folder in folders {
                    ctx.check().at(Stage::DeleteSource)?;
                    let provider = ctx.provider(&folder).at(Stage::DeleteSource)?;
                    provider.sync_dir(&folder).at(Stage::DeleteSource)?;
                }
                // An archive that is not the one the items were read from has others in it now.
                for &at in &tops {
                    let item = &self.items[at];
                    if inside(&item) {
                        let provider = ctx.provider(&item.from).at(Stage::DeleteSource)?;
                        let stage = Stage::DeleteSource;
                        restat(&*provider, &item.from, &item.entry, stage, Walking::Moving)?;
                    }
                }
                repack::take_out(ctx, gone.clone(), Stage::DeleteSource).map_err(|failed| Failed {
                    stage: Stage::DeleteSource,
                    ..failed
                })
            });
            match took {
                Attempt::Done(()) => {
                    for (at, item) in self.items.iter().enumerate() {
                        fate.gone[at] |= inside(&item) && fate.whole[at];
                    }
                }
                Attempt::Skipped => {}
                Attempt::Stop => return,
            }
        }
    }

    /// The items of disks, one by one and a folder after what was in it.
    fn off_disks(&self, ctx: &mut Ctx<'_>, errors: ErrorPolicy, fate: &mut Fate) {
        let mut left = vec![0; self.items.len()];
        for (at, item) in self.items.iter().enumerate().rev() {
            if !fate.gone[at] && item.from.holder().is_none() {
                fate.gone[at] = if item.entry.kind == EntryKind::Dir {
                    fate.whole[at] && left[at] == 0 && self.remove_dir(ctx, item)
                } else {
                    let deleted = ctx.attempt(errors, Some(&item.from), Some(&item.to), |ctx| {
                        self.delete(ctx, item)
                    });
                    if matches!(deleted, Attempt::Stop) {
                        return;
                    }
                    matches!(deleted, Attempt::Done(()))
                };
            }
            if !fate.gone[at]
                && let Some(folder) = item.folder
            {
                left[folder] += 1;
            }
        }
    }

    fn parent(&self, item: &Carried) -> Option<Parent<'_>> {
        let folder = &self.items[item.folder?];
        Some(Parent {
            path: &folder.from,
            entry: &folder.entry,
        })
    }

    /// Deletes the file or link that was read, by the rules of a move to another volume: only while
    /// it is what was read, in the folder where it was.
    fn delete(&self, ctx: &Ctx<'_>, item: &Carried) -> Result<(), Failed> {
        const STAGE: Stage = Stage::DeleteSource;
        ctx.check().at(STAGE)?;
        let provider = ctx.provider(&item.from).at(STAGE)?;
        let now = restat(&*provider, &item.from, &item.entry, STAGE, Walking::Moving)?;
        let was = &item.entry;
        if now.kind == EntryKind::File && (now.size != was.size || now.modified != was.modified) {
            return Err(Walking::Moving.changed(STAGE, &item.from));
        }
        check_parent(&*provider, self.parent(item), STAGE, Walking::Moving)?;
        provider.delete_leaf(&item.from).at(STAGE)
    }

    /// Removes the emptied folder, and says whether it is gone. One that has something in it again
    /// stays. What the Finder keeps about a folder goes with it: an archive leaves that out.
    fn remove_dir(&self, ctx: &mut Ctx<'_>, item: &Carried) -> bool {
        const STAGE: Stage = Stage::DeleteSource;
        let removed = ctx.provider(&item.from).at(STAGE).and_then(|provider| {
            restat(&*provider, &item.from, &item.entry, STAGE, Walking::Moving)?;
            check_parent(&*provider, self.parent(item), STAGE, Walking::Moving)?;
            if let Ok(kept) = item.from.join(FINDER_FILE)
                && item.to.holder().is_some()
            {
                match provider.delete_leaf(&kept) {
                    Err(error) if error.kind() != ErrorKind::NotFound => {
                        return Err(Failed::new(STAGE, error));
                    }
                    _ => {}
                }
            }
            provider.remove_dir(&item.from).at(STAGE)
        });
        match removed {
            Ok(()) => true,
            Err(failed) => {
                ctx.warn(failed, Some(&item.from), Some(&item.to));
                false
            }
        }
    }

    /// Notes what the move has done: an item that is new at its target and gone from where it was,
    /// with all that was in it, is one that was moved. Of any other folder it is what was in it, and
    /// that the folder was made there, or removed here.
    fn record(&self, ctx: &Ctx<'_>, fate: &Fate, log: &mut Log) {
        // Whether an item goes with the folder it was in.
        let mut covered = vec![false; self.items.len()];
        let mut removed = Vec::new();
        for (at, item) in self.items.iter().enumerate() {
            let is_dir = item.entry.kind == EntryKind::Dir;
            if !is_dir && !item.made {
                log.overwritten += 1;
            }
            if let Some(folder) = item.folder
                && covered[folder]
            {
                covered[at] = true;
                continue;
            }
            if fate.gone[at] && (item.made || !is_dir) {
                covered[at] = is_dir;
                log.moves.push(MovedItem {
                    from: item.from.clone(),
                    to: item.to.clone(),
                });
            } else if is_dir {
                if item.made {
                    log.created_dirs.push(item.to.clone());
                }
                if fate.gone[at] {
                    removed.push(item.from.clone());
                }
            }
        }
        // A folder that was removed comes after the ones in it.
        log.removed_dirs.extend(removed.into_iter().rev());
        if log.moves.is_empty() && log.removed_dirs.is_empty() {
            self.record_copies(ctx, log);
        }
    }

    /// Nothing went from where it was, so all there is to undo is what was made: as of a copy.
    fn record_copies(&self, ctx: &Ctx<'_>, log: &mut Log) {
        log.created_dirs.clear();
        log.only_copied = true;
        for item in &self.items {
            let inside_made = item.folder.is_some_and(|folder| self.items[folder].made);
            if item.made && !inside_made {
                log.created.extend(created(ctx, &item.to));
            }
        }
    }
}

/// Notes `path`, which the job made, for the undo of a copy: as `stat` sees it now. An item of an
/// archive has another identity after each change of that archive, which says nothing.
pub(super) fn created(ctx: &Ctx<'_>, path: &VPath) -> Option<CreatedItem> {
    let entry = ctx.provider(path).ok()?.stat(path).ok()?;
    let mut item = CreatedItem::from_entry(path.clone(), &entry);
    if path.holder().is_some() {
        item.identity = None;
    }
    Some(item)
}
