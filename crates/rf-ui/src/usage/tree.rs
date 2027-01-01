//! The folders of a count, kept small: a disk may have hundreds of thousands. Of each there is its name,
//! what it holds, and the kind that fills most of it; the files are only counted in, and read again by
//! [`look`](super::items::look) for the one folder that shows.
//!
//! The folders are in the order in which the count is done with them, each after all that is below it, and
//! the one that was counted last. So nobody has to know the number of anybody: what is in a folder is what
//! stands before it and is deeper.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::time::{Duration, Instant};

use rf_core::{Entry, VPath};
use rf_vfs::{CancelToken, Vfs};

use super::items::{Items, Largest, Row};
use crate::counting::{Apart, How, Look, Step, Sum, bytes_of, count};
use crate::light::hue::{Hue, Weights};

/// The most folders a tree has. Of a disk with more only the upper levels are kept: a folder on the last of
/// them has the sum of all it holds, and is counted anew when it is entered. The folders right in the one
/// that is counted are always there, for that one list was in the memory as a whole anyway.
pub const MOST_FOLDERS: usize = 500_000;

/// How many levels below the one that was counted the sums are of use to others, and how many folders at
/// most: what is known of all folders has room for some 50,000, and much of a disk would push out the rest.
const LEVELS_TO_KEEP: u16 = 4;
pub(super) const MOST_TO_KEEP: usize = 10_000;

/// A folder in a [`Tree`], by its place there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct At(usize);

/// What is known of a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub sum: Sum,
    /// The kind with the most bytes; [`Hue::Folder`] where there are none.
    pub hue: Hue,
    /// The folders in it are not in the tree.
    pub closed: bool,
    /// How many of [`Sum::unreadable`] are online only.
    pub online: u64,
    /// How many folders in it are on another volume. They are in no sum.
    pub elsewhere: u64,
    /// How many of those right in it are counted under another name ([`Apart::Twice`]), and not here.
    pub twice: u64,
}

/// A [`Node`] in as little room as it takes: counts that no disk comes to the end of.
#[derive(Clone, Copy)]
struct Folder {
    bytes: u64,
    files: u32,
    folders: u32,
    unreadable: u32,
    online: u32,
    elsewhere: u32,
    /// Where its name ends in the text of the names. It begins where that of the one before it ends.
    name_end: u32,
    /// Those right in one folder are few.
    twice: u16,
    depth: u16,
    hue: Hue,
    whole: bool,
    closed: bool,
}

/// The names of the folders, one behind the other.
#[derive(Default)]
struct Names {
    text: String,
    /// Those that are no text, by the place of the folder; in the text there is nothing for them.
    odd: BTreeMap<usize, OsString>,
}

/// The folders of a count.
#[derive(Default)]
pub struct Tree {
    folders: Vec<Folder>,
    names: Names,
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the names: nobody is to find them in a log.
        f.debug_struct("Tree")
            .field("folders", &self.folders.len())
            .finish_non_exhaustive()
    }
}

impl Tree {
    /// How many folders it has, the one that was counted among them.
    pub fn len(&self) -> usize {
        self.folders.len()
    }

    /// It never is after a count.
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    /// The folder that was counted.
    pub fn root(&self) -> At {
        At(self.folders.len().saturating_sub(1))
    }

    pub fn node(&self, at: At) -> Node {
        let Some(folder) = self.folders.get(at.0) else {
            return Node::UNKNOWN;
        };
        Node {
            sum: Sum {
                bytes: folder.bytes,
                files: folder.files.into(),
                folders: folder.folders.into(),
                unreadable: folder.unreadable.into(),
                whole: folder.whole,
            },
            hue: folder.hue,
            closed: folder.closed,
            online: folder.online.into(),
            elsewhere: folder.elsewhere.into(),
            twice: folder.twice.into(),
        }
    }

    /// The name of the folder. That which was counted has none here.
    pub fn name(&self, at: At) -> &OsStr {
        if let Some(name) = self.names.odd.get(&at.0) {
            return name;
        }
        let end = |at: usize| self.folders.get(at).map_or(0, |one| one.name_end as usize);
        let start = at.0.checked_sub(1).map_or(0, end);
        let text = self.names.text.get(start..end(at.0));
        OsStr::new(text.unwrap_or_default())
    }

    /// The folders right in the one `at`. It looks at all that is below that one: for a worker.
    pub fn inside(&self, at: At) -> impl Iterator<Item = At> {
        let depth = self.folders.get(at.0).map_or(u16::MAX, |one| one.depth);
        let before = (0..at.0.min(self.folders.len())).rev();
        before
            .take_while(move |one| self.folders[*one].depth > depth)
            .filter(move |one| self.folders[*one].depth == depth + 1)
            .map(At)
    }

    /// The sums that others can use ([`Held::keep`](crate::counting::desk::Held::keep)): those of the
    /// folders near to the one that was counted, which is `root` for them, each after those below it. There
    /// are `most` at most, and of each level all or none: one of which some are missing is of little use.
    pub(super) fn sums(&self, root: &VPath, most: usize) -> Vec<(VPath, Sum)> {
        let counts = self.at_each_depth();
        let mut known = 0;
        let fits = counts.iter().take(usize::from(LEVELS_TO_KEEP) + 1);
        let fits = fits.take_while(|folders| {
            known += **folders;
            known <= most
        });
        let levels = u16::try_from(fits.count()).unwrap_or(LEVELS_TO_KEEP + 1);
        // From behind each folder comes before those below it, which need its path.
        let mut above: Vec<VPath> = Vec::new();
        let mut sums = Vec::new();
        for at in (0..self.folders.len()).rev() {
            let depth = self.folders[at].depth;
            if depth >= levels {
                continue;
            }
            above.truncate(depth.into());
            let path = match above.last() {
                None => Some(root.clone()),
                Some(above) => above.join(self.name(At(at))).ok(),
            };
            // It was made of these names.
            let Some(path) = path else { continue };
            sums.push((path.clone(), self.node(At(at)).sum));
            above.push(path);
        }
        sums.reverse();
        sums
    }

    /// How many folders there are at each depth.
    fn at_each_depth(&self) -> Vec<usize> {
        let mut counts = Vec::new();
        for folder in &self.folders {
            let depth = usize::from(folder.depth);
            if counts.len() <= depth {
                counts.resize(depth + 1, 0);
            }
            counts[depth] += 1;
        }
        counts
    }

    fn push(&mut self, name: &OsStr, mut folder: Folder) {
        let room = u32::MAX as usize - self.names.text.len();
        match name.to_str().filter(|text| text.len() <= room) {
            Some(text) => self.names.text.push_str(text),
            None => {
                self.names.odd.insert(self.folders.len(), name.to_owned());
            }
        }
        folder.name_end = small(self.names.text.len() as u64);
        self.folders.push(folder);
    }

    /// Drops what is deeper than `deepest`. What was above it is closed then.
    fn cut(&mut self, deepest: u16) {
        let all = std::mem::take(self);
        for (at, folder) in all.folders.iter().enumerate() {
            if folder.depth <= deepest {
                let mut folder = *folder;
                folder.closed |= folder.depth == deepest && folder.folders > 0;
                self.push(all.name(At(at)), folder);
            }
        }
    }
}

impl Node {
    /// That of a folder that was not counted.
    pub(super) const UNKNOWN: Node = Node {
        sum: Sum {
            whole: false,
            ..Sum::NONE
        },
        hue: Hue::Folder,
        closed: true,
        online: 0,
        elsewhere: 0,
        twice: 0,
    };
}

/// What there is so far of a count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
}

/// What is told of a count on the way: what was found, and the items right in the folder. The one that the
/// count is in is among them with what was found in it: it may be most of a drive, and take most of the time.
#[derive(Clone, Debug)]
pub struct Growing {
    pub found: Found,
    pub items: Items,
}

/// Counts what is in `folder`, which may be a link to one. It tells `tell` how far it is, no more often than
/// every `gap`. `None` once `cancel` stopped it.
///
/// It blocks: call it on a worker thread.
pub fn grow(
    vfs: &Vfs,
    folder: &VPath,
    cancel: &CancelToken,
    gap: Duration,
    tell: &mut dyn FnMut(Growing),
) -> Option<Tree> {
    grow_to(MOST_FOLDERS, vfs, folder, cancel, gap, tell)
}

/// [`grow`], to a tree of no more than `most` folders.
pub(super) fn grow_to(
    most: usize,
    vfs: &Vfs,
    folder: &VPath,
    cancel: &CancelToken,
    gap: Duration,
    tell: &mut dyn FnMut(Growing),
) -> Option<Tree> {
    let how = How {
        until: None,
        online: false,
        link: true,
        look: &|_| Look::Enter,
    };
    let mut grower = Grower::new(folder, most);
    let mut told = Instant::now();
    count(vfs, folder, &how, cancel, &mut |step| {
        grower.take(step);
        if told.elapsed() >= gap {
            tell(grower.so_far());
            told = Instant::now();
        }
    })?;
    let mut tree = grower.tree;
    tree.folders.shrink_to_fit();
    tree.names.text.shrink_to_fit();
    Some(tree)
}

/// Puts a [`Tree`] together from what a count tells.
struct Grower {
    tree: Tree,
    /// How many names the path of the folder that is counted has.
    start: usize,
    most: usize,
    /// What is deeper is not kept.
    deepest: u16,
    /// The folders that are not done, as far as something is known of them, each in one before it.
    open: Vec<Open>,
    /// The folder whose files were told of last, and how deep it is: a list comes in one piece.
    last: Option<(VPath, u16)>,
    found: Found,
    /// What is right in the folder that is counted, as far as it is done.
    top: Largest,
    /// The folder of those that the count is in.
    inside: Option<Inside>,
}

/// A folder right in the one that is counted, and what was found in it so far.
struct Inside {
    name: OsString,
    found: Found,
}

/// What the files and folders in a folder that is not done come to.
#[derive(Default)]
struct Open {
    depth: u16,
    weights: Weights,
    online: u64,
    elsewhere: u64,
    /// Only of the folder itself.
    twice: u64,
}

impl Grower {
    fn new(folder: &VPath, most: usize) -> Grower {
        Grower {
            tree: Tree::default(),
            start: names_in(folder),
            most,
            deepest: u16::MAX,
            open: Vec::new(),
            last: None,
            found: Found::default(),
            top: Largest::default(),
            inside: None,
        }
    }

    fn take(&mut self, step: Step<'_>) {
        match step {
            Step::File { folder, entry } => self.file(folder, entry),
            Step::Done { folder, sum } => self.done(folder, sum),
            Step::LeftOut { folder, why } => {
                let depth = self.depth(folder);
                let above = depth.saturating_sub(1);
                match why {
                    Apart::Online => self.open(depth).online += 1,
                    Apart::Elsewhere => self.open(above).elsewhere += 1,
                    Apart::Twice => self.open(above).twice += 1,
                }
            }
        }
    }

    fn file(&mut self, folder: &VPath, entry: &Entry) {
        let depth = match &self.last {
            Some((last, depth)) if last == folder => *depth,
            _ => {
                let depth = self.depth(folder);
                self.last = Some((folder.clone(), depth));
                depth
            }
        };
        let bytes = bytes_of(entry);
        self.found.files += 1;
        self.found.bytes = self.found.bytes.saturating_add(bytes);
        self.open(depth).weights.add(Hue::of_entry(entry), bytes);
        if depth == 0 {
            self.top.add(bytes, || Row::file(entry));
        } else {
            let found = &mut self.inside(folder).found;
            found.files += 1;
            found.bytes = found.bytes.saturating_add(bytes);
        }
    }

    fn done(&mut self, path: &VPath, sum: Sum) {
        let depth = self.depth(path);
        let open = self.open.pop_if(|open| open.depth == depth);
        let open = open.unwrap_or_default();
        let node = Node {
            sum,
            hue: open.weights.heaviest().unwrap_or(Hue::Folder),
            closed: depth == self.deepest && sum.folders > 0,
            online: open.online,
            elsewhere: open.elsewhere,
            twice: open.twice,
        };
        let name = path.file_name().unwrap_or_default();
        if depth > 0 {
            self.found.folders += 1;
            let above = self.open(depth - 1);
            above.weights.add_all(&open.weights);
            above.online += open.online;
            above.elsewhere += open.elsewhere;
        }
        if depth == 1 {
            self.top.add(sum.bytes, || Row::folder(name, &node, None));
            self.inside = None;
        } else if depth > 1 {
            self.inside(path).found.folders += 1;
        }
        if depth <= self.deepest {
            let name = if depth == 0 { OsStr::new("") } else { name };
            self.tree.push(name, node.pack(depth));
            self.mind_the_most();
        }
    }

    /// Leaves out the deepest levels when there are too many folders.
    fn mind_the_most(&mut self) {
        if self.tree.len() < self.most || self.deepest <= 1 {
            return;
        }
        // Some room is made at once, or the next folders would soon do it again.
        let room = self.most - self.most / 8;
        let mut kept = 0;
        let fits = self.tree.at_each_depth().into_iter().take_while(|folders| {
            kept += folders;
            kept <= room
        });
        let levels = u16::try_from(fits.count()).unwrap_or(u16::MAX);
        self.deepest = levels.saturating_sub(1).clamp(1, self.deepest - 1);
        self.tree.cut(self.deepest);
    }

    /// What is known of the folder at `depth` that is not done.
    fn open(&mut self, depth: u16) -> &mut Open {
        if self.open.last().is_none_or(|open| open.depth < depth) {
            self.open.push(Open {
                depth,
                ..Open::default()
            });
        }
        let last = self.open.len() - 1;
        &mut self.open[last]
    }

    /// The folder right in the one that is counted that `folder` is, or is in.
    fn inside(&mut self, folder: &VPath) -> &mut Inside {
        let start = self.start;
        self.inside.get_or_insert_with(|| {
            let path = folder.as_local();
            let name = path.and_then(|path| path.components().nth(start));
            Inside {
                name: name.map_or_else(OsString::new, |name| name.as_os_str().to_owned()),
                found: Found::default(),
            }
        })
    }

    fn depth(&self, folder: &VPath) -> u16 {
        let depth = names_in(folder).saturating_sub(self.start);
        u16::try_from(depth).unwrap_or(u16::MAX)
    }

    fn so_far(&self) -> Growing {
        let mut top = self.top.clone();
        if let Some(Inside { name, found }) = self.inside.as_ref().filter(|it| it.found.bytes > 0) {
            let mut node = Node::UNKNOWN;
            node.sum.bytes = found.bytes;
            node.sum.files = found.files;
            node.sum.folders = found.folders;
            let mut weights = Weights::default();
            let open = self.open.iter().filter(|open| open.depth > 0);
            open.for_each(|open| weights.add_all(&open.weights));
            node.hue = weights.heaviest().unwrap_or(Hue::Folder);
            top.add(found.bytes, || Row::folder(name, &node, None));
        }
        Growing {
            found: self.found,
            items: top.finish(),
        }
    }
}

impl Node {
    fn pack(&self, depth: u16) -> Folder {
        Folder {
            bytes: self.sum.bytes,
            files: small(self.sum.files),
            folders: small(self.sum.folders),
            unreadable: small(self.sum.unreadable),
            online: small(self.online),
            elsewhere: small(self.elsewhere),
            name_end: 0,
            twice: u16::try_from(self.twice).unwrap_or(u16::MAX),
            depth,
            hue: self.hue,
            whole: self.sum.whole,
            closed: self.closed,
        }
    }
}

fn small(number: u64) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
}

fn names_in(folder: &VPath) -> usize {
    folder
        .as_local()
        .map_or(0, |path| path.components().count())
}
