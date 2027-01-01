//! What takes the room of a disk or of a folder, as plain state: the folders that were entered, each with
//! its items from the largest on, and what the window says of the count. The window shows one folder at a
//! time, as tiles ([`tiles`]) and as a list, which both are the rows here.
//!
//! No disk is read here. [`Usage::act`] says what the worker is to do ([`work`]), and [`Usage::answer`]
//! takes what comes of it. What shows stays until there is something else to show: while a folder is entered
//! it is the one it is in, and while all is counted again it is what was counted before. An answer that
//! nobody waits for any more is known by its number.
//!
//! Nothing is deleted from here. What the user finds is shown in a pane, and dealt with there.

pub mod items;
#[cfg(test)]
mod tests;
pub mod tiles;
pub mod tree;
pub mod work;

use std::ffi::OsString;
use std::sync::Arc;

use rf_core::{Os, VPath};
use rf_vfs::{NameFolding, is_within};

pub use items::{Items, Level, MOST_ROWS, Rest, Row, Unlisted};
pub use tiles::{MOST_TILES, Tile};
pub use tree::{Found, MOST_FOLDERS, Node};
pub use work::{Answer, Errand};

use work::Task;

/// What the window is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub folder: VPath,
    /// It is a whole drive, so that what was found can be held against what is used.
    pub drive: bool,
}

/// What goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Nothing: what shows is all there is.
    Still,
    /// All is being counted. What was found so far shows, or what was counted before.
    Counting(Found),
    /// A folder is being entered. Where it has to be counted for that, this is what was found in it so far.
    Entering {
        name: OsString,
        found: Option<Found>,
    },
    /// The count was stopped, and what shows is what was found until then.
    Stopped,
    /// The worker broke off.
    Failed,
}

/// What the user does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    /// Goes into the folder in this row; a file is only chosen.
    Enter(usize),
    /// Chooses this row.
    Choose(usize),
    /// Goes back to the folder that the one that shows is in, or stays where a folder is being entered.
    Up,
    /// Goes back to this one of the folders that lead here, the one that was asked for being 0.
    To(usize),
    /// Chooses the row so many further down.
    Move(i32),
    ShowInPane,
    CountAgain,
    Stop,
}

/// What is to be done for the window.
#[derive(Debug)]
pub enum UsageEffect {
    /// The worker is to do this, and nothing else any more.
    Work(Errand),
    /// The worker is to stop.
    Stop,
    /// The active pane is to show this item.
    Show(VPath),
}

/// What there is to say of what shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    /// Of a whole drive: the bytes that were found, and those that are used.
    pub of_drive: Option<(u64, u64)>,
    /// How many folders could not be read.
    pub unreadable: u64,
    /// How many were left out because they are online only.
    pub online: u64,
    /// How many were left out because they are on another drive.
    pub elsewhere: u64,
    /// Why the files of the folder itself are not among the items.
    pub unlisted: Option<Unlisted>,
    /// Something in it is not as it was when it was counted.
    pub changed: bool,
}

#[derive(Debug)]
pub struct Usage {
    subject: Subject,
    /// Where that is without the links in its path, when it is another path and the count has come to it.
    real: Option<VPath>,
    /// How much of the drive is used.
    used: Option<u64>,
    /// The folders that were entered, each in the one before it: the last one shows.
    levels: Vec<Level>,
    stage: Stage,
    /// That of the last errand. What comes of another is not looked at.
    number: u64,
    /// Something below has changed since it was counted,
    changed: bool,
    /// or since the count that goes on began.
    changed_since: bool,
}

impl Usage {
    /// Counts `subject`.
    pub fn new(subject: Subject) -> (Usage, Vec<UsageEffect>) {
        let mut usage = Usage {
            subject,
            real: None,
            used: None,
            levels: Vec::new(),
            stage: Stage::Still,
            number: 0,
            changed: false,
            changed_since: false,
        };
        let effects = usage.count();
        (usage, effects)
    }

    /// The window is for `subject` from now on, which is counted.
    pub fn turn_to(&mut self, subject: Subject) -> Vec<UsageEffect> {
        self.subject = subject;
        self.used = None;
        self.levels.clear();
        self.changed = false;
        self.count()
    }

    pub fn act(&mut self, what: Do) -> Vec<UsageEffect> {
        match what {
            Do::Enter(row) => self.enter(row),
            Do::Choose(row) => {
                self.choose(row);
                Vec::new()
            }
            Do::Up if self.is_entering() => self.stop(),
            Do::Up => self.back_to(self.levels.len().saturating_sub(2)),
            Do::To(level) => self.back_to(level),
            Do::Move(rows) => {
                let rows = isize::try_from(rows).unwrap_or(0);
                let last = self.rows().len().saturating_sub(1);
                self.choose(self.cursor().saturating_add_signed(rows).min(last));
                Vec::new()
            }
            Do::ShowInPane => vec![UsageEffect::Show(self.chosen())],
            // What is being counted is new enough, unless something has changed meanwhile.
            Do::CountAgain if self.is_counting() && !self.changed_since => Vec::new(),
            Do::CountAgain => self.count(),
            Do::Stop => self.stop(),
        }
    }

    /// Takes what came of the errand `number`, or how far it is.
    pub fn answer(&mut self, number: u64, answer: Answer) {
        if number != self.number {
            return;
        }
        match (answer, &mut self.stage) {
            (Answer::SoFar { growing, .. }, Stage::Entering { found, .. }) => {
                *found = Some(growing.found);
            }
            (Answer::SoFar { growing, used }, Stage::Counting(found)) => {
                *found = growing.found;
                self.used = used;
                // What was counted to the end is worth more than a part of what it is now.
                if self.levels.iter().all(|level| level.from.is_none()) {
                    let level = Level::so_far(self.subject.folder.clone(), growing);
                    self.replace(vec![level]);
                }
            }
            (Answer::Done { levels, .. }, Stage::Entering { .. }) => {
                self.levels.extend(levels);
                self.rest();
            }
            (Answer::Done { levels, used }, Stage::Counting(_)) => {
                self.used = used;
                self.replace(levels);
                self.changed = self.changed_since;
                self.rest();
            }
            (Answer::At(real), Stage::Counting(_)) => self.real = Some(real),
            // Of a folder in it, it says nothing new of the disk.
            (Answer::At(_), _) | (_, Stage::Still | Stage::Stopped | Stage::Failed) => {}
        }
    }

    /// Nothing comes of the errand `number`: the worker broke off.
    pub fn failed(&mut self, number: u64) {
        if number == self.number && self.is_busy() {
            self.stage = Stage::Failed;
        }
    }

    /// Something in `folders` has changed.
    pub fn touched(&mut self, folders: &[VPath]) {
        let folding = NameFolding::of(Os::CURRENT);
        let root = &self.subject.folder;
        let is_below = |folder: &VPath| is_within(&folder.outermost(), root, folding);
        if folders.iter().any(is_below) {
            self.changed = true;
            self.changed_since = true;
        }
    }

    fn enter(&mut self, row: usize) -> Vec<UsageEffect> {
        self.choose(row);
        // While all is counted the worker has no time for a folder, and there is no tree to find it in.
        let shown = self.levels.last().filter(|_| !self.is_counting());
        let Some(level) = shown else {
            return Vec::new();
        };
        let Some(row) = level.items.rows.get(row).filter(|row| row.dir) else {
            return Vec::new();
        };
        let Ok(folder) = level.folder.join(&row.name) else {
            return Vec::new();
        };
        let task = match (&level.from, row.at) {
            (Some((tree, _)), Some(at)) => Task::Look {
                tree: Arc::clone(tree),
                at,
                folder,
                asked: false,
            },
            _ => Task::Count {
                folder,
                drive: false,
                way: Vec::new(),
            },
        };
        let name = row.name.clone();
        self.stage = Stage::Entering { name, found: None };
        self.errand(task)
    }

    fn choose(&mut self, row: usize) {
        if let Some(level) = self.levels.last_mut()
            && row < level.items.rows.len()
        {
            level.chosen = Some(row);
        }
    }

    fn back_to(&mut self, level: usize) -> Vec<UsageEffect> {
        let effects = if self.is_entering() {
            self.stop()
        } else {
            Vec::new()
        };
        if level + 1 < self.levels.len() {
            self.levels.truncate(level + 1);
            if !self.is_counting() {
                self.rest();
            }
        }
        effects
    }

    /// Counts all, and comes back to the folder that shows.
    fn count(&mut self) -> Vec<UsageEffect> {
        let names = self.levels.iter().skip(1);
        let names = names.filter_map(|level| level.folder.file_name());
        let task = Task::Count {
            folder: self.subject.folder.clone(),
            drive: self.subject.drive,
            way: names.map(ToOwned::to_owned).collect(),
        };
        self.stage = Stage::Counting(Found::default());
        // The link may lead elsewhere by now.
        self.real = None;
        self.changed_since = false;
        self.errand(task)
    }

    fn errand(&mut self, task: Task) -> Vec<UsageEffect> {
        self.number += 1;
        let (number, real) = (self.number, self.real.clone());
        vec![UsageEffect::Work(Errand { number, task, real })]
    }

    fn stop(&mut self) -> Vec<UsageEffect> {
        if !self.is_busy() {
            return Vec::new();
        }
        self.number += 1;
        self.rest();
        vec![UsageEffect::Stop]
    }

    /// Nothing goes on any more.
    fn rest(&mut self) {
        let is_whole = |level: &Level| level.from.is_some();
        self.stage = if self.levels.last().is_some_and(is_whole) {
            Stage::Still
        } else {
            Stage::Stopped
        };
    }

    /// Shows `levels` in the place of what shows: no more of them than now, since the user may have gone back
    /// meanwhile, and with the same rows chosen.
    fn replace(&mut self, levels: Vec<Level>) {
        let old = std::mem::replace(&mut self.levels, levels);
        self.levels.truncate(old.len().max(1));
        for (level, old) in self.levels.iter_mut().zip(&old) {
            let name = old.chosen.and_then(|row| old.items.rows.get(row));
            let is_it = |row: &Row| name.is_some_and(|old| old.name == row.name);
            level.chosen = level.items.rows.iter().position(is_it);
        }
    }

    fn is_counting(&self) -> bool {
        matches!(self.stage, Stage::Counting(_))
    }

    fn is_entering(&self) -> bool {
        matches!(self.stage, Stage::Entering { .. })
    }

    /// The item that is chosen, or the folder itself when there is nothing in it.
    fn chosen(&self) -> VPath {
        let Some(level) = self.levels.last() else {
            return self.subject.folder.clone();
        };
        let row = level.items.rows.get(self.cursor());
        let item = row.and_then(|row| level.folder.join(&row.name).ok());
        item.unwrap_or_else(|| level.folder.clone())
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    /// The folder that is counted, by each name it is known by: the one it was asked for by, and where the
    /// links in that lead.
    pub fn names(&self) -> impl Iterator<Item = &VPath> {
        std::iter::once(&self.subject.folder).chain(&self.real)
    }

    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    /// Whether the worker has something to do, which [`Do::Stop`] stops.
    pub fn is_busy(&self) -> bool {
        self.is_counting() || self.is_entering()
    }

    /// The folders that lead to the one that shows, which is the last: [`Do::To`] goes back to one. Empty
    /// before anything was found.
    pub fn way(&self) -> impl ExactSizeIterator<Item = &VPath> {
        self.levels.iter().map(|level| &level.folder)
    }

    /// The folder that shows.
    pub fn folder(&self) -> &VPath {
        let shown = self.levels.last().map(|level| &level.folder);
        shown.unwrap_or(&self.subject.folder)
    }

    /// What the folder that shows holds, and its kind. While it is counted, what was found.
    pub fn node(&self) -> Option<Node> {
        self.levels.last().map(|level| level.node)
    }

    /// The items that are listed, the largest first.
    pub fn rows(&self) -> &[Row] {
        self.levels.last().map_or(&[], |level| &level.items.rows)
    }

    /// The items that are not.
    pub fn rest_of_rows(&self) -> Rest {
        let shown = self.levels.last();
        shown.map_or_else(Rest::default, |level| level.items.rest)
    }

    /// The row that is chosen: the first one until the user chooses another. 0 too when there are none.
    pub fn cursor(&self) -> usize {
        let shown = self.levels.last();
        shown.and_then(|level| level.chosen).unwrap_or(0)
    }

    /// The picture of the folder that shows, in a box of `width` and `height` pixels. The items are rows.
    pub fn tiles(&self, width: f32, height: f32) -> Vec<Tile> {
        let sizes: Vec<u64> = self.rows().iter().map(|row| row.sum.bytes).collect();
        tiles::tiles(&sizes, self.rest_of_rows().bytes, width, height)
    }

    /// What the tile of the rest stands for among `tiles`.
    pub fn rest_of(&self, tiles: &[Tile]) -> Rest {
        let mut has_tile = vec![false; self.rows().len()];
        for item in tiles.iter().filter_map(|tile| tile.item) {
            if let Some(has_tile) = has_tile.get_mut(item) {
                *has_tile = true;
            }
        }
        let mut rest = self.rest_of_rows();
        let rows = self.rows().iter().zip(has_tile);
        for (row, _) in rows.filter(|(_, has_tile)| !has_tile) {
            rest.add(row.sum.bytes);
        }
        rest
    }

    /// How far the count of a drive is, from 0 to 1. `None` when nothing is counted, or nobody knows how
    /// much there is.
    pub fn progress(&self) -> Option<f32> {
        match (&self.stage, self.used) {
            (Stage::Counting(found), Some(used)) if used > 0 => {
                Some(items::share(found.bytes.min(used), used.into()))
            }
            _ => None,
        }
    }

    pub fn note(&self) -> Note {
        let Some(level) = self.levels.last() else {
            return Note::default();
        };
        let Node { sum, .. } = level.node;
        // What a part of the drive holds says nothing of the whole.
        let is_all = self.levels.len() == 1 && level.from.is_some();
        let used = self.used.filter(|_| is_all && self.subject.drive);
        Note {
            of_drive: used.map(|used| (sum.bytes, used)),
            unreadable: sum.unreadable.saturating_sub(level.node.online),
            online: level.node.online,
            elsewhere: level.node.elsewhere,
            unlisted: level.unlisted,
            changed: self.changed || level.differs,
        }
    }
}

impl Level {
    /// What is known of `folder` while it is counted.
    fn so_far(folder: VPath, growing: tree::Growing) -> Level {
        let mut node = Node::UNKNOWN;
        node.sum.bytes = growing.found.bytes;
        node.sum.files = growing.found.files;
        node.sum.folders = growing.found.folders;
        Level {
            folder,
            node,
            items: growing.items,
            unlisted: None,
            differs: false,
            chosen: None,
            from: None,
        }
    }
}
