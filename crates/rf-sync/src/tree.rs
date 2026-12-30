//! The two sides in one tree.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rf_core::{EntryKind, Error, ErrorKind, Scheme, VPath};
use rf_vfs::sort::sort_by_name;
use rf_vfs::{CancelToken, NameFolding, Provider, Vfs, fold_name, is_within};

use crate::content;
use crate::read::{Inside, MOST, Node, Reading};

/// Two times this far apart are the same: FAT keeps even seconds only.
pub const TOLERANCE: Duration = Duration::from_secs(2);

/// Which of the two folders.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    #[must_use]
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// What to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub left: VPath,
    pub right: VPath,
    /// How the names of the two sides are told apart: by the rule of the side that tells fewer of
    /// them apart.
    pub folding: NameFolding,
    /// Whether files of one size are read and compared byte by byte, whatever their times say.
    pub content: bool,
}

/// How far a comparison is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It reads the folders; `items` of both sides so far.
    Reading { items: u64 },
    /// It reads the files: so many of `of`, and `bytes` of one side.
    Comparing { files: u64, of: u64, bytes: u64 },
}

/// Why two folders were not compared.
#[derive(Debug)]
pub enum Refused {
    /// Both are one folder.
    SameFolder,
    /// One is in the other.
    OneInTheOther,
    /// One is no folder of a disk: an archive's, the trash, a collection.
    NotADisk(Side),
    /// There are more than [`MOST`] items on one side.
    TooMany,
    /// The folder of this side cannot be read, or was gone before the end.
    Io(Side, Error),
    Cancelled,
}

/// How the two sides of a row are beside one another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Same,
    OnlyLeft,
    OnlyRight,
    LeftNewer,
    RightNewer,
    /// They are not alike, and no time tells which is the newer.
    Differs,
}

/// Why nothing can be done about a row. Such a row has no rows below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trouble {
    /// The folder, or with [`Ask::content`] the file, could not be read on this side.
    Unread(Side, ErrorKind),
    /// The file changed while it was read.
    Changing,
    /// Another drive is mounted there, which is not looked into.
    OtherDisk,
    /// Its side has another item whose name is the same one for the other side.
    NameTwice,
    /// The two are of different kinds: a file and a folder, say.
    KindDiffers,
    /// It is neither a file nor a folder nor a link.
    Special,
}

/// One side of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Its name, when that is not the row's.
    pub name: Option<OsString>,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Its content is with a cloud drive's server alone.
    pub online_only: bool,
}

/// A name that is on one of the sides, or on both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The left side's name, or the right side's where the left has none.
    pub name: OsString,
    /// How many folders below the compared ones it is in.
    pub depth: u16,
    /// The row of the folder it is in; `None` for one right in the compared folders.
    pub parent: Option<usize>,
    /// The place after the last row below it: its own and one more when there is none.
    pub end: usize,
    pub left: Option<Found>,
    pub right: Option<Found>,
    /// Of a folder that both sides have it is [`State::Same`]: what is in it has rows of its own.
    pub state: State,
    pub trouble: Option<Trouble>,
}

impl Row {
    pub fn side(&self, side: Side) -> Option<&Found> {
        match side {
            Side::Left => self.left.as_ref(),
            Side::Right => self.right.as_ref(),
        }
    }

    pub fn is_dir(&self) -> bool {
        let dir = |found: &Option<Found>| found.as_ref().is_none_or(|f| f.kind == EntryKind::Dir);
        dir(&self.left) && dir(&self.right)
    }

    /// Its name on `side`, or the one it would get there.
    pub fn name_on(&self, side: Side) -> &OsStr {
        let own = self.side(side).and_then(|found| found.name.as_deref());
        own.unwrap_or(&self.name)
    }
}

/// Two folders beside one another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compared {
    pub left: VPath,
    pub right: VPath,
    /// Every folder before what is in it, and of one folder the folders before the files, each in
    /// the natural order of the names.
    pub rows: Vec<Row>,
}

impl Compared {
    pub fn root(&self, side: Side) -> &VPath {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    /// Where the row `at` is on `side`, or would be. `None` for a name that no path can hold there.
    pub fn path(&self, at: usize, side: Side) -> Option<VPath> {
        let mut on_the_way = Vec::new();
        let mut above = Some(self.rows.get(at)?);
        while let Some(row) = above {
            on_the_way.push(row.name_on(side));
            above = row.parent.map(|folder| &self.rows[folder]);
        }
        let mut path = self.root(side).clone();
        for name in on_the_way.into_iter().rev() {
            path = path.join(name).ok()?;
        }
        Some(path)
    }

    /// The rows right below `at`, or with `None` those right in the compared folders.
    pub fn children(&self, at: Option<usize>) -> impl Iterator<Item = usize> + '_ {
        let (mut next, end) = match at {
            Some(at) => (at + 1, self.rows.get(at).map_or(0, |row| row.end)),
            None => (0, self.rows.len()),
        };
        std::iter::from_fn(move || {
            let here = (next < end).then_some(next)?;
            next = self.rows[here].end;
            Some(here)
        })
    }
}

/// Compares two folders of disks with all that is below them. Both are read to their ends at the same
/// time, then put beside one another; links are compared as links and never followed.
pub fn compare(
    ask: &Ask,
    vfs: &Vfs,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<Compared, Refused> {
    compare_up_to(ask, vfs, cancel, tell, MOST)
}

fn compare_up_to(
    ask: &Ask,
    vfs: &Vfs,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
    most: usize,
) -> Result<Compared, Refused> {
    let provider = |path: &VPath, side| match path.scheme() {
        Scheme::Local => vfs.provider(path).map_err(|e| Refused::Io(side, e)),
        _ => Err(Refused::NotADisk(side)),
    };
    let left_disk = provider(&ask.left, Side::Left)?;
    let right_disk = provider(&ask.right, Side::Right)?;
    apart(ask, &left_disk, &right_disk)?;
    let tell_items = |items| tell(Stage::Reading { items });
    let reading = Reading::new(cancel, &tell_items);
    let (left, right) = std::thread::scope(|scope| {
        let right = scope.spawn(|| reading.read(&*right_disk, &ask.right, Side::Right, most));
        let left = reading.read(&*left_disk, &ask.left, Side::Left, most);
        (left, right.join())
    });
    let right = right.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    let (left, right) = match (left, right) {
        (Ok(left), Ok(right)) => (left, right),
        // The side that gave up says why, and the other only that it was told to stop.
        (Err(Refused::Cancelled) | Ok(_), Err(why)) | (Err(why), _) => return Err(why),
    };
    let mut merged = Merged {
        left,
        right,
        ask,
        rows: Vec::new(),
        to_read: Vec::new(),
    };
    merged.run(cancel)?;
    let to_read = merged.to_read;
    let mut compared = Compared {
        left: ask.left.clone(),
        right: ask.right.clone(),
        rows: merged.rows,
    };
    content::look(
        &mut compared,
        &to_read,
        (&*left_disk, &*right_disk),
        cancel,
        tell,
    )?;
    Ok(compared)
}

/// Refuses one folder twice, and a folder beside one that it is in.
fn apart(ask: &Ask, left: &Arc<dyn Provider>, right: &Arc<dyn Provider>) -> Result<(), Refused> {
    let ids = (
        left.stat_target(&ask.left).map(|entry| entry.identity()),
        right.stat_target(&ask.right).map(|entry| entry.identity()),
    );
    let (one, other) = match ids {
        (Err(error), _) => return Err(Refused::Io(Side::Left, error)),
        (_, Err(error)) => return Err(Refused::Io(Side::Right, error)),
        (Ok(one), Ok(other)) => (one, other),
    };
    // The way without a link in it: one folder may be reached by two.
    let real_left = left.resolved(&ask.left).unwrap_or_else(|| ask.left.clone());
    let real_right = right
        .resolved(&ask.right)
        .unwrap_or_else(|| ask.right.clone());
    let left_in = is_within(&real_left, &real_right, ask.folding);
    let right_in = is_within(&real_right, &real_left, ask.folding);
    if (one.is_some() && one == other) || (left_in && right_in) {
        return Err(Refused::SameFolder);
    }
    if left_in || right_in {
        return Err(Refused::OneInTheOther);
    }
    Ok(())
}

/// The items of one name on the two sides, by their places among what was read.
#[derive(Clone, Copy, Debug)]
struct Pair {
    left: Option<usize>,
    right: Option<usize>,
    twice: bool,
}

struct Merged<'a> {
    left: Vec<Node>,
    right: Vec<Node>,
    ask: &'a Ask,
    rows: Vec<Row>,
    /// The rows whose two sides are to be read to tell whether they are alike.
    to_read: Vec<usize>,
}

impl Merged<'_> {
    /// Puts the two sides beside one another. It keeps the folders it is in in a list: a tree may be
    /// deeper than a thread has stack for.
    fn run(&mut self, cancel: &CancelToken) -> Result<(), Refused> {
        // What was read begins with the folder itself.
        let first = self.pairs(
            items_in(&self.left, Some(0)),
            items_in(&self.right, Some(0)),
        );
        let mut open = vec![(None, first.into_iter())];
        while let Some((folder, pairs)) = open.last_mut() {
            let folder: Option<usize> = *folder;
            let Some(pair) = pairs.next() else {
                if let Some(folder) = folder {
                    self.rows[folder].end = self.rows.len();
                }
                open.pop();
                continue;
            };
            let at = self.rows.len();
            if at.is_multiple_of(1024) && cancel.is_cancelled() {
                return Err(Refused::Cancelled);
            }
            let depth = u16::try_from(open.len() - 1).unwrap_or(u16::MAX);
            let row = self.row(pair, depth, folder, at);
            let goes_in = row.trouble.is_none() && row.is_dir();
            if self.is_to_be_read(&row) {
                self.to_read.push(at);
            }
            self.rows.push(row);
            if goes_in {
                let below = self.pairs(
                    items_in(&self.left, pair.left),
                    items_in(&self.right, pair.right),
                );
                open.push((Some(at), below.into_iter()));
            }
        }
        Ok(())
    }

    /// The items of a folder of both sides by their names, in the order they are shown in.
    fn pairs(&self, left: Range<usize>, right: Range<usize>) -> Vec<Pair> {
        let mut pairs = Vec::with_capacity(left.len().max(right.len()));
        let mut by_name: HashMap<&OsStr, usize> = right
            .clone()
            .map(|at| (self.right[at].name.as_os_str(), at))
            .collect();
        let (mut alone_left, mut alone_right) = (Vec::new(), Vec::new());
        for at in left {
            match by_name.remove(self.left[at].name.as_os_str()) {
                Some(other) => pairs.push(Pair {
                    left: Some(at),
                    right: Some(other),
                    twice: false,
                }),
                None => alone_left.push(at),
            }
        }
        alone_right
            .extend(right.filter(|&at| by_name.contains_key(self.right[at].name.as_os_str())));
        drop(by_name);
        self.pair_by_folded_name(&mut pairs, &alone_left, &alone_right);
        let named = pairs.into_iter().map(|pair| (pair, self.name(pair)));
        let (mut folders, mut files): (Vec<_>, Vec<_>) =
            named.partition(|(pair, _)| self.is_a_folder(*pair));
        sort_by_name(&mut folders, |(_, name)| name);
        sort_by_name(&mut files, |(_, name)| name);
        folders.extend(files);
        folders.into_iter().map(|(pair, _)| pair).collect()
    }

    /// Pairs the items whose very names are on their side alone: with the only one of the other side
    /// whose name is the same for the file system that tells fewer names apart. Where that takes two
    /// of one side for one, which of them the other side's is cannot be told.
    fn pair_by_folded_name(&self, pairs: &mut Vec<Pair>, left: &[usize], right: &[usize]) {
        #[derive(Default)]
        struct Alike {
            left: Vec<usize>,
            right: Vec<usize>,
            taken: bool,
        }
        let alone = |left, right, twice| Pair { left, right, twice };
        if self.ask.folding == NameFolding::Exact {
            pairs.extend(left.iter().map(|&at| alone(Some(at), None, false)));
            pairs.extend(right.iter().map(|&at| alone(None, Some(at), false)));
            return;
        }
        if left.is_empty() && right.is_empty() {
            return;
        }
        let mut alike: HashMap<String, Alike> = HashMap::new();
        let key = |name: &OsStr| fold_name(name, self.ask.folding);
        for &at in left {
            alike
                .entry(key(&self.left[at].name))
                .or_default()
                .left
                .push(at);
        }
        for &at in right {
            let names = alike.entry(key(&self.right[at].name)).or_default();
            names.right.push(at);
        }
        for pair in &*pairs {
            if let Some(names) = alike.get_mut(&key(self.name(*pair))) {
                names.taken = true;
            }
        }
        for names in alike.into_values() {
            if let (&[one], &[other], false) = (&*names.left, &*names.right, names.taken) {
                pairs.push(alone(Some(one), Some(other), false));
                continue;
            }
            let twice = names.taken || names.left.len() > 1 || names.right.len() > 1;
            pairs.extend(names.left.iter().map(|&at| alone(Some(at), None, twice)));
            pairs.extend(names.right.iter().map(|&at| alone(None, Some(at), twice)));
        }
    }

    fn name(&self, pair: Pair) -> &OsStr {
        let left = pair.left.map(|at| self.left[at].name.as_os_str());
        left.or_else(|| pair.right.map(|at| self.right[at].name.as_os_str()))
            .unwrap_or_default()
    }

    fn is_a_folder(&self, pair: Pair) -> bool {
        let dir = |nodes: &[Node], at: Option<usize>| {
            at.is_some_and(|at| nodes[at].kind == EntryKind::Dir)
        };
        dir(&self.left, pair.left) || dir(&self.right, pair.right)
    }

    fn row(&self, pair: Pair, depth: u16, parent: Option<usize>, at: usize) -> Row {
        let name = self.name(pair).to_owned();
        let found = |node: &Node| Found {
            name: (node.name != name).then(|| node.name.clone()),
            kind: node.kind,
            size: node.size,
            modified: node.modified,
            online_only: node.online_only,
        };
        let left = pair.left.map(|at| &self.left[at]);
        let right = pair.right.map(|at| &self.right[at]);
        let trouble = trouble(left, right, pair.twice);
        let state = match (left, right) {
            (Some(left), Some(right)) => beside(left, right),
            (Some(_), None) => State::OnlyLeft,
            (None, _) => State::OnlyRight,
        };
        Row {
            left: left.map(found),
            right: right.map(found),
            name,
            depth,
            parent,
            end: at + 1,
            state,
            trouble,
        }
    }

    /// Whether what `row` says of its two sides is not known before they are read.
    fn is_to_be_read(&self, row: &Row) -> bool {
        let (Some(left), Some(right)) = (&row.left, &row.right) else {
            return false;
        };
        if row.trouble.is_some() {
            return false;
        }
        match left.kind {
            EntryKind::Symlink => true,
            EntryKind::File => {
                // Reading one that is online only would fetch it.
                let reads = self.ask.content && !left.online_only && !right.online_only;
                reads && left.size == right.size
            }
            EntryKind::Dir | EntryKind::Other => false,
        }
    }
}

/// The items in the folder `at`, by their places in `nodes`; none of what is not there.
fn items_in(nodes: &[Node], at: Option<usize>) -> Range<usize> {
    match at.map(|at| &nodes[at].inside) {
        Some(Inside::Items(items)) => items.clone(),
        Some(Inside::Unread(_) | Inside::OtherDisk) | None => 0..0,
    }
}

fn trouble(left: Option<&Node>, right: Option<&Node>, twice: bool) -> Option<Trouble> {
    if twice {
        return Some(Trouble::NameTwice);
    }
    if let (Some(left), Some(right)) = (left, right)
        && left.kind != right.kind
    {
        return Some(Trouble::KindDiffers);
    }
    let sides = [(Side::Left, left), (Side::Right, right)];
    sides.into_iter().find_map(|(side, node)| {
        let node = node?;
        match &node.inside {
            _ if node.kind == EntryKind::Other => Some(Trouble::Special),
            Inside::Items(_) => None,
            Inside::Unread(why) => Some(Trouble::Unread(side, *why)),
            Inside::OtherDisk => Some(Trouble::OtherDisk),
        }
    })
}

/// How two items of one name are beside one another by what a list tells of them.
fn beside(left: &Node, right: &Node) -> State {
    match (left.kind, right.kind) {
        (EntryKind::Dir, EntryKind::Dir) => State::Same,
        (one, other) if one != other => State::Differs,
        _ => match newer(left.modified, right.modified) {
            State::Same if left.size != right.size => State::Differs,
            newer => newer,
        },
    }
}

/// Which of two times is the later: [`State::Same`] for neither, and [`State::Differs`] where one is
/// not known.
pub(crate) fn newer(left: Option<SystemTime>, right: Option<SystemTime>) -> State {
    let (Some(left), Some(right)) = (left, right) else {
        return State::Differs;
    };
    if left.duration_since(right).is_ok_and(|by| by > TOLERANCE) {
        State::LeftNewer
    } else if right.duration_since(left).is_ok_and(|by| by > TOLERANCE) {
        State::RightNewer
    } else {
        State::Same
    }
}

#[cfg(test)]
mod tests;
