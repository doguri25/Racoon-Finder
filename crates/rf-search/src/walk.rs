//! The walk over the folders below one, which reports what it finds as it goes; and the look at the
//! places that are known ([`Query::places`]), which stands for it in a search for them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use rf_core::{Attributes, Entry, EntryKind, Error, ErrorKind, Result, VPath};
use rf_vfs::{CancelToken, Provider};

use crate::content::Found;
use crate::query::{Query, Scope};

/// The most items a search gives a list: it stops there and says so ([`Walked::limited`]), so
/// that a search of a whole drive cannot fill the memory.
pub const MAX_FOUND: usize = 200_000;

/// How long what was found waits at first to be reported, so that a few items show at once.
const FIRST_WAIT: Duration = Duration::from_millis(50);
/// How long it waits later on, and how long at most between two [`Step::Progress`].
const WAIT: Duration = Duration::from_millis(200);
/// The wait grows by this for every thousand items reported: the longer a list is, the more it
/// costs to put new rows in.
const WAIT_PER_THOUSAND: Duration = Duration::from_millis(5);

/// What the walk reports while it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Items found, never none. Each one's `name` is its path from the folder the walk started
    /// in (`보고서/3월/a.txt`), which [`item_path`] turns into its address, and its `label` its
    /// own name when that is another.
    Found(Vec<Entry>),
    /// How many folders have been read.
    Progress { folders: u64 },
}

/// What a walk that ended did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Walked {
    /// How many folders were read, the one it started in too. In a search for known places none is
    /// read: how many were looked at then, each once, on the way to them.
    pub folders: u64,
    /// How many folders could not be read, or not to their end.
    pub unread_folders: u64,
    /// How many files whose content was looked for could not be read, or are kept online only
    /// ([`Attributes::OFFLINE`]): reading one would download it.
    pub unread_files: u64,
    /// It stopped at the most items it may give.
    pub limited: bool,
}

/// The address of the item whose name in a walk's report is `name`, below `root`. `None` for a
/// name that is no path down from there (an absolute one, one with `..`), which no walk gives.
pub fn item_path(root: &VPath, name: &OsStr) -> Option<VPath> {
    let mut path = None;
    for part in Path::new(name).components() {
        let Component::Normal(part) = part else {
            return None;
        };
        path = Some(path.as_ref().unwrap_or(root).join(part).ok()?);
    }
    path
}

/// A folder the walk is still to read: its path from the root, and how deep it lies (0 the
/// root).
struct Folder {
    path: PathBuf,
    depth: u32,
}

/// What was found and is not reported yet, and when it is.
struct Reporter<'a> {
    report: &'a mut dyn FnMut(Step),
    found: Vec<Entry>,
    /// How many items were reported or wait to be.
    count: usize,
    last: Instant,
    told: Instant,
    folders: u64,
    /// What could not be read, for [`look_again`].
    unread: Vec<PathBuf>,
}

impl<'a> Reporter<'a> {
    fn new(report: &'a mut dyn FnMut(Step)) -> Reporter<'a> {
        Reporter {
            report,
            found: Vec::new(),
            count: 0,
            last: Instant::now(),
            told: Instant::now(),
            folders: 0,
            unread: Vec::new(),
        }
    }

    fn take(&mut self, entry: Entry) {
        self.found.push(entry);
        self.count += 1;
    }

    /// Reports what waited long enough.
    fn tick(&mut self) {
        let reported = self.count - self.found.len();
        let wait = if reported == 0 {
            FIRST_WAIT
        } else {
            WAIT + WAIT_PER_THOUSAND * u32::try_from(reported / 1_000).unwrap_or(u32::MAX)
        };
        if !self.found.is_empty() && self.last.elapsed() >= wait {
            self.flush();
        }
        if self.told.elapsed() >= WAIT {
            self.told = Instant::now();
            (self.report)(Step::Progress {
                folders: self.folders,
            });
        }
    }

    fn flush(&mut self) {
        if !self.found.is_empty() {
            (self.report)(Step::Found(std::mem::take(&mut self.found)));
        }
        self.last = Instant::now();
    }
}

/// Reads the folders below `root` that `scope` lets it into, nearest first, and reports the
/// items that meet `query`, at most `limit` of them, as it finds them (in no order), and now and
/// then how far it is.
///
/// It enters folders alone (`EntryKind::Dir`), never what a link leads to, so it ends whatever
/// the links do; a link is an item like any other. A folder below that cannot be read is counted
/// and passed by. `Err` is for `root` itself, or [`Error::Cancelled`] once `cancel` is: what was
/// found and not reported yet is dropped then.
///
/// Of a query for known places ([`Query::places`]) no folder is read at all. Each of the places is looked
/// at, once, and each folder on the way to one of them, so that it finds what a walk would: none in a
/// folder that is hidden or left out, behind a link or too deep.
pub fn walk(
    provider: &dyn Provider,
    root: &VPath,
    query: &Query,
    scope: &Scope,
    limit: usize,
    cancel: &CancelToken,
    report: &mut dyn FnMut(Step),
) -> Result<Walked> {
    let mut reporter = Reporter::new(report);
    if let Some(places) = &query.places {
        // A walk would tell of a folder that is not there, or that cannot be come to.
        provider.stat(root)?;
        let mut ways = Ways::new(provider, root, query, scope, cancel);
        let walked = ways.look(places.0.below(root), limit, &mut reporter)?;
        cancel.check()?;
        reporter.flush();
        return Ok(walked);
    }
    let first = Folder {
        path: PathBuf::new(),
        depth: 0,
    };
    let walked = read_from(
        provider,
        root,
        query,
        scope,
        limit,
        cancel,
        first,
        &mut reporter,
    )?;
    cancel.check()?;
    reporter.flush();
    Ok(walked)
}

/// What [`look_again`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LookedAgain {
    pub found: Vec<Entry>,
    /// The folders that could not be read, and the files whose content could not be, by their
    /// paths from the root: what is there, or whether it still fits, cannot be told.
    pub unread: Vec<PathBuf>,
}

/// What a walk of `root` for `query` within `scope` finds at the item it calls `name`, as it is
/// now: the item itself, and for a folder what is below it, at most `limit` items. For a list
/// that a walk made before, once the item may have changed. `keep`: the item itself is given
/// also when it does not meet the query (any more), as long as it is at one of the places the query
/// is for, if it is for known ones. Nothing when it is gone, or a walk does not
/// come there: a folder on the way is hidden or left out, or it lies too deep. What cannot be
/// read below it is named ([`LookedAgain::unread`]).
///
/// `Err` when the item, or a folder on the way to it, cannot be looked at, or once `cancel` is
/// cancelled.
#[allow(
    clippy::too_many_arguments,
    reason = "a walk's own, and which item of it"
)]
pub fn look_again(
    provider: &dyn Provider,
    root: &VPath,
    name: &OsStr,
    keep: bool,
    query: &Query,
    scope: &Scope,
    limit: usize,
    cancel: &CancelToken,
) -> Result<LookedAgain> {
    let path = Path::new(name);
    let parts = path.components().count();
    let Some(parent) = path.parent() else {
        return Ok(LookedAgain::default());
    };
    let depth = u32::try_from(parts.saturating_sub(1)).unwrap_or(u32::MAX);
    if scope.depth.is_some_and(|deepest| depth > deepest) {
        return Ok(LookedAgain::default());
    }
    let places = query.places.as_ref().zip(item_path(root, name));
    let (is_one, known) = match &places {
        Some((places, path)) => (places.0.has(path), Some(places.0.below(path))),
        None => (true, None),
    };
    if !is_one && known.as_ref().is_some_and(Vec::is_empty) {
        return Ok(LookedAgain::default());
    }
    // The folders on the way, from the root down: a walk enters each of them.
    let mut on_the_way: Vec<&Path> = parent
        .ancestors()
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    on_the_way.reverse();
    for folder in on_the_way {
        let entered = look_at(provider, root, folder.as_os_str())?
            .is_some_and(|entry| entry.kind == EntryKind::Dir && scope.lets_in(&entry));
        if !entered {
            return Ok(LookedAgain::default());
        }
    }
    let Some(entry) = look_at(provider, root, name)?.filter(|entry| scope.lets_in(entry)) else {
        return Ok(LookedAgain::default());
    };
    let kind = entry.kind;
    let mut found = Vec::new();
    let mut unread = Vec::new();
    // No path for the root's own items.
    let dir = item_path(root, parent.as_os_str()).unwrap_or_else(|| root.clone());
    if is_one
        && (keep
            || (query.matches_entry(&entry)
                && holds(provider, &dir, &entry, query, cancel)? == Some(true)))
    {
        found.push(below(parent, entry));
    }
    if kind == EntryKind::Dir && scope.depth.is_none_or(|deepest| depth < deepest) {
        let mut take = |step: Step| {
            if let Step::Found(entries) = step {
                found.extend(entries);
            }
        };
        let mut reporter = Reporter::new(&mut take);
        if let Some(known) = known {
            let mut ways = Ways::new(provider, root, query, scope, cancel);
            ways.entered.insert(path.to_path_buf(), true);
            let known = known.into_iter().map(|way| path.join(way).into());
            ways.look(known.collect(), limit, &mut reporter)?;
        } else {
            let first = Folder {
                path: path.to_path_buf(),
                depth: depth + 1,
            };
            read_from(
                provider,
                root,
                query,
                scope,
                limit,
                cancel,
                first,
                &mut reporter,
            )?;
        }
        reporter.flush();
        unread = reporter.unread;
    }
    Ok(LookedAgain { found, unread })
}

/// The item a walk of `root` calls `name`, as it is now; `None` when nothing is there.
fn look_at(provider: &dyn Provider, root: &VPath, name: &OsStr) -> Result<Option<Entry>> {
    let Some(path) = item_path(root, name) else {
        return Ok(None);
    };
    match provider.stat(&path) {
        Ok(entry) => Ok(Some(entry)),
        Err(error) => match error.kind() {
            // A file where a folder on the way was.
            ErrorKind::NotFound | ErrorKind::NotADirectory => Ok(None),
            _ => Err(error),
        },
    }
}

/// The look at places that are known, for [`walk`] and [`look_again`]: it asks for each of them, and for
/// each folder on the way to one, once.
struct Ways<'a> {
    provider: &'a dyn Provider,
    root: &'a VPath,
    query: &'a Query,
    scope: &'a Scope,
    cancel: &'a CancelToken,
    /// The folders that were looked at, by their ways from the root: whether a walk would read them.
    entered: HashMap<PathBuf, bool>,
    /// How many folders were asked for, the root too.
    folders: u64,
    /// The folders that could not be looked at, and those of the items that could not be.
    unread: HashSet<PathBuf>,
}

impl<'a> Ways<'a> {
    fn new(
        provider: &'a dyn Provider,
        root: &'a VPath,
        query: &'a Query,
        scope: &'a Scope,
        cancel: &'a CancelToken,
    ) -> Ways<'a> {
        Ways {
            provider,
            root,
            query,
            scope,
            cancel,
            entered: HashMap::new(),
            folders: 1,
            unread: HashSet::new(),
        }
    }

    /// Looks at the places with these ways from the root, and reports those that meet the query. `Err`
    /// once it is cancelled.
    fn look(
        &mut self,
        mut ways: Vec<OsString>,
        limit: usize,
        reporter: &mut Reporter<'_>,
    ) -> Result<Walked> {
        ways.sort_unstable();
        ways.dedup();
        let mut walked = Walked::default();
        for way in ways {
            self.cancel.check()?;
            let path = Path::new(&way);
            let parent = path.parent().unwrap_or(Path::new(""));
            let depth = parent.components().count();
            let too_deep = self
                .scope
                .depth
                .is_some_and(|deepest| depth > usize::try_from(deepest).unwrap_or(usize::MAX));
            let entered = !too_deep && self.enters(parent, reporter);
            reporter.folders = self.folders;
            if !entered || !self.is_known(&way) {
                // The disk was asked for that, and may be slow: what was found does not wait for it.
                reporter.tick();
                continue;
            }
            match look_at(self.provider, self.root, &way) {
                Ok(Some(entry))
                    if self.scope.lets_in(&entry) && self.query.matches_entry(&entry) =>
                {
                    // No path for the root's own items.
                    let dir = item_path(self.root, parent.as_os_str());
                    let dir = dir.as_ref().unwrap_or(self.root);
                    match holds(self.provider, dir, &entry, self.query, self.cancel)? {
                        Some(false) => {}
                        Some(true) if reporter.count < limit => reporter.take(below(parent, entry)),
                        Some(true) => {
                            walked.limited = true;
                            break;
                        }
                        None => {
                            walked.unread_files += 1;
                            reporter.unread.push(path.to_path_buf());
                        }
                    }
                }
                Ok(_) => {}
                Err(_) => {
                    self.unread.insert(parent.to_path_buf());
                    reporter.unread.push(path.to_path_buf());
                }
            }
            reporter.tick();
        }
        walked.folders = self.folders;
        walked.unread_folders = u64::try_from(self.unread.len()).unwrap_or(u64::MAX);
        Ok(walked)
    }

    /// Whether what is at `way` is one of the places now ([`Places::has`](crate::query::Places::has)).
    fn is_known(&self, way: &OsStr) -> bool {
        let places = self.query.places.as_ref();
        places
            .is_none_or(|places| item_path(self.root, way).is_some_and(|path| places.0.has(&path)))
    }

    /// Whether a walk would read the folder at `way`: it is a folder, and none on the way to it is
    /// hidden or left out. One that cannot be looked at is noted as unread.
    fn enters(&mut self, way: &Path, reporter: &mut Reporter<'_>) -> bool {
        let mut enters = true;
        let mut open = Vec::new();
        for folder in way.ancestors().filter(|way| !way.as_os_str().is_empty()) {
            if let Some(known) = self.entered.get(folder) {
                enters = *known;
                break;
            }
            open.push(folder);
        }
        while let Some(folder) = open.pop() {
            enters = enters && self.would_read(folder, reporter);
            self.entered.insert(folder.to_path_buf(), enters);
        }
        enters
    }

    /// Whether a walk that came to the folder `way` is in would read it.
    fn would_read(&mut self, way: &Path, reporter: &mut Reporter<'_>) -> bool {
        self.folders += 1;
        let Ok(entry) = look_at(self.provider, self.root, way.as_os_str()) else {
            self.unread.insert(way.to_path_buf());
            reporter.unread.push(way.to_path_buf());
            return false;
        };
        entry.is_some_and(|entry| entry.kind == EntryKind::Dir && self.scope.lets_in(&entry))
    }
}

/// Reads the folder `first` and those below it, for [`walk`] and [`look_again`]. `Err` when
/// `first` is the root and cannot be read, or once `cancel` is cancelled.
#[allow(
    clippy::too_many_arguments,
    reason = "a walk's own, and where it goes from"
)]
fn read_from(
    provider: &dyn Provider,
    root: &VPath,
    query: &Query,
    scope: &Scope,
    limit: usize,
    cancel: &CancelToken,
    first: Folder,
    reporter: &mut Reporter<'_>,
) -> Result<Walked> {
    let mut walked = Walked::default();
    let mut waiting = VecDeque::from([first]);
    while let Some(folder) = waiting.pop_front() {
        cancel.check()?;
        let at_root = folder.depth == 0;
        let dir = if at_root {
            root.clone()
        } else if let Some(dir) = item_path(root, folder.path.as_os_str()) {
            dir
        } else {
            walked.unread_folders += 1;
            reporter.unread.push(folder.path);
            continue;
        };
        // The files to read once the folder is closed: reading takes long.
        let mut unread: Vec<Entry> = Vec::new();
        let goes_on = scope.depth.is_none_or(|depth| folder.depth < depth);
        let listed = provider.list(&dir, cancel, &mut |batch| {
            for entry in batch {
                if !scope.lets_in(&entry) {
                    continue;
                }
                if entry.kind == EntryKind::Dir && goes_on {
                    waiting.push_back(Folder {
                        path: folder.path.join(&entry.name),
                        depth: folder.depth + 1,
                    });
                }
                if query.matches_entry(&entry) {
                    if query.reads_content() {
                        unread.push(entry);
                    } else if reporter.count < limit {
                        reporter.take(below(&folder.path, entry));
                    } else {
                        walked.limited = true;
                    }
                }
            }
            reporter.tick();
        });
        match listed {
            Ok(()) => {}
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(error) if at_root => return Err(error),
            Err(_) => {
                walked.unread_folders += 1;
                reporter.unread.push(folder.path.clone());
            }
        }
        walked.folders += 1;
        reporter.folders = walked.folders;
        for entry in unread {
            cancel.check()?;
            match holds(provider, &dir, &entry, query, cancel)? {
                Some(false) => {}
                Some(true) if reporter.count < limit => {
                    reporter.take(below(&folder.path, entry));
                }
                Some(true) => walked.limited = true,
                None => {
                    walked.unread_files += 1;
                    reporter.unread.push(folder.path.join(&entry.name));
                }
            }
            if walked.limited {
                break;
            }
            reporter.tick();
        }
        if walked.limited {
            break;
        }
        reporter.tick();
    }
    Ok(walked)
}

/// `entry` of the folder at `path` below the root, as the walk reports it.
fn below(path: &Path, mut entry: Entry) -> Entry {
    if !path.as_os_str().is_empty() {
        let name = path.join(&entry.name).into_os_string();
        entry.label = Some(std::mem::replace(&mut entry.name, name));
    }
    entry
}

/// Whether the file `entry` of `dir` holds what `query` looks for in it; `None` when it cannot be
/// read, or not without downloading it.
fn holds(
    provider: &dyn Provider,
    dir: &VPath,
    entry: &Entry,
    query: &Query,
    cancel: &CancelToken,
) -> Result<Option<bool>> {
    let Some(content) = &query.content else {
        return Ok(Some(true));
    };
    if entry.attributes.contains(Attributes::OFFLINE) {
        return Ok(None);
    }
    let Ok(mut file) = dir
        .join(&entry.name)
        .map_err(Error::from)
        .and_then(|path| provider.open_read(&path))
    else {
        return Ok(None);
    };
    match content.found_in(&mut file, cancel) {
        Ok(found) => Ok(Some(found == Found::Yes)),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Err(Error::Cancelled),
        Err(_) => Ok(None),
    }
}
