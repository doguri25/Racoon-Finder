//! Where the files of the table are by now, as the records of the jobs tell that this app has done since
//! the search. A file is known again by the way it went: another one that takes its name in the meantime
//! was never compared, and is not it.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use rf_core::VPath;
use rf_jobs::{MovedItem, TrashedItem, UndoRecord};
use rf_sync::dups::File;

/// Where a file is that is not where it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// A job moved it here, or a folder it is in.
    At(VPath),
    /// It is in the trash, or in a folder there: `item`, which went when the file was `at` this path.
    Trashed { item: Arc<TrashedItem>, at: VPath },
}

/// The files that are not where they were found, by their number.
#[derive(Debug, Default)]
pub(super) struct Places(HashMap<usize, Place>);

impl Places {
    /// Whether the file `number` is where it was found.
    pub(super) fn is_there(&self, number: usize) -> bool {
        !self.0.contains_key(&number)
    }

    /// The file `number`, found at `path`, is there no more, and no job tells where it went.
    pub(super) fn lose(&mut self, number: usize, path: &VPath) {
        let item = Arc::new(TrashedItem {
            original: path.clone(),
            location: None,
            stamp: None,
        });
        let at = path.clone();
        self.0.insert(number, Place::Trashed { item, at });
    }

    /// Takes in what a job did, as `record` has it. `files` are those of the table in their order; the
    /// numbers of those it was about are told.
    pub(super) fn follow<'a>(
        &mut self,
        files: &(impl Iterator<Item = &'a File> + Clone),
        record: &UndoRecord,
    ) -> Vec<usize> {
        match record {
            UndoRecord::Trashed { items } => {
                let sent = Names::of(items.iter().map(|item| (&item.original, item)));
                // Those of one folder have it in common.
                let mut shared: HashMap<&VPath, Arc<TrashedItem>> = HashMap::new();
                self.each_here(files, |here| {
                    let item = *sent.over(here).next()?;
                    let shared = shared.entry(&item.original);
                    let item = shared.or_insert_with(|| Arc::new(item.clone()));
                    Some(Place::Trashed {
                        item: Arc::clone(item),
                        at: here.clone(),
                    })
                })
            }
            UndoRecord::Restored { items } => self.come_back(files, items),
            UndoRecord::Moved { moves, .. } => {
                let ways = ways(moves);
                self.each_here(files, |here| {
                    let way = ways.over(here).next()?;
                    way.lead(here).map(Place::At)
                })
            }
            // Each got its name in the folder it is in, and that may have got another one too.
            UndoRecord::RenamedMany { items } => {
                let ways = ways(items);
                self.each_here(files, |here| {
                    let lead = |path: Option<VPath>, way: &&MovedItem| way.lead(&path?);
                    let mut over = ways.over(here).peekable();
                    over.peek()?;
                    over.fold(Some(here.clone()), lead).map(Place::At)
                })
            }
            UndoRecord::Renamed { from, to } => {
                let way = MovedItem {
                    from: from.clone(),
                    to: to.clone(),
                };
                let ways = ways(std::slice::from_ref(&way));
                self.each_here(files, |here| {
                    let way = ways.over(here).next()?;
                    way.lead(here).map(Place::At)
                })
            }
            UndoRecord::Synced { steps, .. } => {
                let steps = steps.iter();
                steps.flat_map(|step| self.follow(files, step)).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Puts each file that is not in the trash where `goes` says that it went, if it says so.
    fn each_here<'a>(
        &mut self,
        files: &(impl Iterator<Item = &'a File> + Clone),
        mut goes: impl FnMut(&VPath) -> Option<Place>,
    ) -> Vec<usize> {
        let mut went = Vec::new();
        for (number, file) in files.clone().enumerate() {
            let here = match self.0.get(&number) {
                None => &file.path,
                Some(Place::At(here)) => here,
                Some(Place::Trashed { .. }) => continue,
            };
            if let Some(place) = goes(here) {
                self.put(number, file, place);
                went.push(number);
            }
        }
        went
    }

    /// The `items` came back from the trash.
    fn come_back<'a>(
        &mut self,
        files: &(impl Iterator<Item = &'a File> + Clone),
        items: &[TrashedItem],
    ) -> Vec<usize> {
        let mut back = Vec::new();
        if self.0.is_empty() {
            return back;
        }
        let items: HashMap<&VPath, &TrashedItem> =
            items.iter().map(|item| (&item.original, item)).collect();
        for (number, file) in files.clone().enumerate() {
            let Some(Place::Trashed { item, at }) = self.0.get(&number) else {
                continue;
            };
            if items
                .get(&item.original)
                .is_some_and(|it| is_same(item, it))
            {
                let at = at.clone();
                self.put(number, file, Place::At(at));
                back.push(number);
            }
        }
        back
    }

    fn put(&mut self, number: usize, file: &File, place: Place) {
        if matches!(&place, Place::At(at) if *at == file.path) {
            self.0.remove(&number);
        } else {
            self.0.insert(number, place);
        }
    }
}

/// Whether the item `back` that left the trash is the one that was `sent` there, as far as is known: a hard
/// link that a redo puts back in its place is not.
fn is_same(sent: &TrashedItem, back: &TrashedItem) -> bool {
    let number = |item: &TrashedItem| item.stamp.and_then(|stamp| stamp.identity);
    if let (Some(sent), Some(back)) = (number(sent), number(back)) {
        return sent == back;
    }
    match (&sent.location, &back.location) {
        (Some(sent), Some(back)) => sent == back,
        _ => true,
    }
}

trait Lead {
    /// Where `path`, the item that moved or what is in it, is after the move.
    fn lead(&self, path: &VPath) -> Option<VPath>;
}

impl Lead for MovedItem {
    fn lead(&self, path: &VPath) -> Option<VPath> {
        if *path == self.from {
            return Some(self.to.clone());
        }
        let below = path.as_local()?.strip_prefix(self.from.as_local()?).ok()?;
        let mut names = below.iter();
        names.try_fold(self.to.clone(), |path, name| path.join(name).ok())
    }
}

fn ways(moves: &[MovedItem]) -> Names<'_, &MovedItem> {
    Names::of(moves.iter().map(|way| (&way.from, way)))
}

/// Something known of some paths, to be found for what is in them too.
struct Names<'a, T> {
    known: HashMap<Cow<'a, [u8]>, T>,
    /// How long they are, the longest last: most of the paths that are asked for need no more than a look
    /// at whether a name ends there.
    lengths: BTreeSet<usize>,
}

/// `path` as text, in which the path of a folder above it is what it begins with.
fn text(path: &VPath) -> Cow<'_, [u8]> {
    match path.as_local() {
        Some(path) => Cow::Borrowed(path.as_os_str().as_encoded_bytes()),
        None => Cow::Owned(path.to_string().into_bytes()),
    }
}

impl<'a, T> Names<'a, T> {
    fn of(known: impl Iterator<Item = (&'a VPath, T)>) -> Names<'a, T> {
        let known: HashMap<_, _> = known.map(|(path, it)| (text(path), it)).collect();
        Names {
            lengths: known.keys().map(|text| text.len()).collect(),
            known,
        }
    }

    /// What is known of `path` and of the folders it is in, from the inside out.
    fn over(&self, path: &VPath) -> impl Iterator<Item = &T> {
        let text = text(path);
        let ends = |len: usize| {
            let next = text.get(len).copied();
            next.map_or(len == text.len(), |next| {
                std::path::is_separator(char::from(next))
            })
        };
        let over = self.lengths.iter().rev().filter(|len| ends(**len));
        let known: Vec<&T> = over
            .filter_map(|len| self.known.get(&text[..*len]))
            .collect();
        known.into_iter()
    }
}
