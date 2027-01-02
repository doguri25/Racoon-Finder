//! The list of all that wears a label or a tag ([`crate::gathered`]): each item is looked at where it is, by
//! the threads that look at those of a collection ([`super::collected`]), on all drives at once.
//!
//! Before that the disk is asked that its folder is on. Another one may have the place of the disk that the item
//! is on, and a file of the same path there is not the one that was labeled: it is not looked at, and the row
//! says that the disk is not connected. What a drive has not told by the time the list shows is taken for that
//! too, until it answers.
//!
//! An item that is not where it was may have been renamed by another program. Its folder is listed then, which
//! finds it by its number ([`crate::stickers::meet`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use rf_core::{Entry, Missing, VPath, VolumeId};
use rf_vfs::{Change, Vfs};

use super::collected::{PATIENCE, Teller, look, row_of};
use super::disks::{disk_of, folder_there};
use super::{LoadEvent, LoadRequest, Snapshot, Worker, emit};
use crate::collections::{Kept, row_path};
use crate::pane::put_in_order;
use crate::stickers::disks::DiskSeen;
use crate::stickers::wearers::Wearer;
use crate::stickers::{Stickers, Wears};

/// How long the list waits at most while its items still come in: there can be very many.
const LONGEST: Duration = Duration::from_secs(5);
/// The most folders that are listed to find what is not where it was.
const FOLDERS_LISTED: usize = 200;

/// Which disks the folders of the items are on, each asked once.
pub(super) struct Disks {
    vfs: Vfs,
    stickers: Arc<Stickers>,
    folders: HashMap<VPath, OnceLock<Option<DiskSeen>>>,
    /// Those found, by the numbers of their volumes.
    found: Mutex<Vec<(Option<VolumeId>, DiskSeen)>>,
}

impl Disks {
    pub(super) fn new<'a>(
        vfs: Vfs,
        stickers: Arc<Stickers>,
        items: impl Iterator<Item = &'a VPath>,
    ) -> Disks {
        let folders = items.filter_map(VPath::parent);
        Disks {
            vfs,
            stickers,
            folders: folders.map(|folder| (folder, OnceLock::new())).collect(),
            found: Mutex::default(),
        }
    }

    /// The disk that the item at `path` is on, or would be; `None` when it does not tell. Blocks.
    pub(super) fn of(&self, path: &VPath) -> Option<&DiskSeen> {
        let folder = self.folders.get(&path.parent()?)?;
        folder.get_or_init(|| self.ask(path)).as_ref()
    }

    fn ask(&self, path: &VPath) -> Option<DiskSeen> {
        let folder = folder_there(&self.vfs, path)?;
        let provider = self.vfs.provider(&folder).ok()?;
        // A volume that is mounted on a folder has another number than what is around it.
        let number = provider.stat_target(&folder).ok()?.volume_id;
        let is_it = |(known, disk): &&(Option<VolumeId>, DiskSeen)| {
            number.is_some() && *known == number && disk.has(&folder)
        };
        if let Some((_, disk)) = self.found().iter().find(is_it) {
            return Some(disk.clone());
        }
        let disk = disk_of(&self.vfs, &folder, &self.stickers)?;
        self.found().push((number, disk.clone()));
        Some(disk)
    }

    fn found(&self) -> MutexGuard<'_, Vec<(Option<VolumeId>, DiskSeen)>> {
        lock(&self.found)
    }

    /// All disks found so far, one that is mounted in another before that.
    pub(super) fn all(&self) -> Vec<DiskSeen> {
        let mut all: Vec<DiskSeen> = Vec::new();
        for (_, disk) in &*self.found() {
            if !all.contains(disk) {
                all.push(disk.clone());
            }
        }
        let depth = |seen: &DiskSeen| {
            let root = seen.root.as_local();
            root.map_or(0, |root| root.components().count())
        };
        all.sort_by_key(|seen| std::cmp::Reverse(depth(seen)));
        all
    }
}

/// The row of `wearer` while its disk is not there, or as long as nobody knows.
fn away_row(wearer: &Wearer, stickers: &Stickers) -> Entry {
    let mut entry = row_of(&wearer.kept);
    entry.name = stickers.away_name(wearer);
    entry.missing = Some(Missing::Offline);
    entry
}

/// The folders of the items that are not where they were.
#[derive(Default)]
struct Gone {
    new: Vec<VPath>,
    listed: HashSet<VPath>,
}

impl Gone {
    /// Takes those of the rows `entries`.
    fn note(&mut self, entries: &[Entry]) {
        let gone = entries
            .iter()
            .filter(|entry| entry.missing == Some(Missing::Gone));
        let folders = gone.filter_map(|entry| row_path(&entry.name)?.parent());
        self.new.extend(folders);
    }

    /// Those that are to be listed now.
    fn take_folders(&mut self) -> Vec<VPath> {
        let mut folders = std::mem::take(&mut self.new);
        folders.retain(|folder| {
            self.listed.len() < FOLDERS_LISTED && self.listed.insert(folder.clone())
        });
        folders
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The labels and tags that the list is found by, and which disks they know to be there.
struct Basis {
    stickers: Stickers,
    told: Vec<DiskSeen>,
}

impl Worker {
    /// The work of a `request` for all that wears `what` by `stickers`: the disks that its items are on
    /// ([`LoadEvent::Disk`]), by what the list was found ([`LoadEvent::Wearing`]), and the list, before what is
    /// known only later.
    pub(super) fn send_wearing(&self, request: &LoadRequest, stickers: &Snapshot, what: &Wears) {
        let generation = request.generation;
        let Snapshot(stickers) = stickers;
        let wearers = Arc::new(stickers.wearers(what));
        let items: Arc<[Kept]> = wearers.iter().map(|one| one.kept.clone()).collect();
        let disks = Arc::new(Disks::new(
            self.vfs.clone(),
            Arc::clone(stickers),
            wearers.iter().map(|one| &one.kept.path),
        ));
        let teller: Teller = {
            let (vfs, stickers) = (self.vfs.clone(), Arc::clone(stickers));
            let (wearers, disks) = (Arc::clone(&wearers), Arc::clone(&disks));
            Arc::new(move |at, is_away| {
                let wearer = &wearers[at];
                let disk = (!is_away).then(|| disks.of(&wearer.kept.path)).flatten();
                if !disk.is_some_and(|disk| stickers.is_on(wearer, disk)) {
                    return away_row(wearer, &stickers);
                }
                let entry = look(&vfs, &wearer.kept);
                if entry.missing == Some(Missing::Offline) {
                    return away_row(wearer, &stickers);
                }
                entry
            })
        };
        let basis = Mutex::new(Basis {
            stickers: Stickers::clone(stickers),
            told: Vec::new(),
        });
        // Which disks are there is told before the rows that are on them.
        let tell_disks = || {
            let mut basis = lock(&basis);
            let new = disks.all().into_iter();
            let new: Vec<DiskSeen> = new.filter(|disk| !basis.told.contains(disk)).collect();
            for seen in &new {
                basis.stickers.disk_seen(seen);
                self.tell(LoadEvent::Disk {
                    generation,
                    seen: Box::new(seen.clone()),
                });
            }
            let is_first = basis.told.is_empty();
            if is_first || !new.is_empty() {
                let stickers = Snapshot(Arc::new(basis.stickers.clone()));
                self.tell(LoadEvent::Wearing {
                    generation,
                    stickers,
                });
            }
            basis.told.extend(new);
            basis.stickers.clone()
        };
        let gone = Mutex::new(Gone::default());
        let list = |known: Vec<Option<Entry>>| {
            let now = Snapshot(Arc::new(tell_disks()));
            let known = known.into_iter().zip(wearers.iter());
            let mut entries: Vec<Entry> = known
                .map(|(known, wearer)| known.unwrap_or_else(|| away_row(wearer, stickers)))
                .collect();
            lock(&gone).note(&entries);
            let sort = request.sort;
            let by_now = LoadRequest {
                stickers: now,
                ..request.clone()
            };
            put_in_order(&mut entries, sort, &by_now.aside_for(sort));
            self.tell(LoadEvent::Listed {
                generation,
                entries,
            });
            self.find_moved(generation, &gone, &by_now.stickers);
        };
        let later = |known: Vec<(usize, Entry)>| {
            let now = Snapshot(Arc::new(tell_disks()));
            let entries: Vec<Entry> = known.iter().map(|(_, entry)| entry.clone()).collect();
            lock(&gone).note(&entries);
            let changes = known.into_iter().flat_map(|(at, entry)| {
                // It showed as one that is away.
                let away = stickers.away_name(&wearers[at]);
                let other = (away != entry.name).then_some(Change::Removed(away));
                other.into_iter().chain([Change::Upsert(entry)])
            });
            self.tell(LoadEvent::Changes {
                generation,
                changes: changes.collect(),
            });
            self.find_moved(generation, &gone, &now);
        };
        let is_enough = |start: Instant, last: Instant| {
            last.elapsed() >= PATIENCE || start.elapsed() >= LONGEST
        };
        self.ask_for(&items, teller, &is_enough, &mut { list }, &later);
    }

    pub(super) fn tell(&self, event: LoadEvent) {
        if !self.cancel.is_cancelled() {
            emit(&self.shared, event);
        }
    }

    /// Lists the folders of what is `gone`, each once: what was renamed there is found so, and the labels and
    /// tags change, by which the list does.
    fn find_moved(&self, generation: u64, gone: &Mutex<Gone>, stickers: &Snapshot) {
        let look = self.look(generation);
        let folders = lock(gone).take_folders();
        for folder in folders {
            if self.cancel.is_cancelled() {
                return;
            }
            let Ok(provider) = self.vfs.provider(&folder) else {
                continue;
            };
            let mut rows: Vec<Entry> = Vec::new();
            let mut sink = |batch| rows.extend::<Vec<Entry>>(batch);
            if provider.list(&folder, &self.cancel, &mut sink).is_ok() {
                look.at_folder(&folder, rows, stickers);
            }
        }
    }
}

#[cfg(test)]
mod tests;
