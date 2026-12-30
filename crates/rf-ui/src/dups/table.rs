//! The table of the duplicates: a line for each group with those of its files below it, and which of the
//! files are to go. One file of each group stays, whatever is chosen.
//!
//! A file has a number, by its place among those of all the groups; a line, by its place in the table.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::{VPath, VolumeId};
use rf_jobs::{Alike, CreatedItem, DedupeAct, JobReport, JobSpec, TransferItem};
use rf_sync::dups::{By, Dups, File, Group, Keep, pick};

use super::places::Places;

/// Where the keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Way {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
    /// To the head of a group.
    GroupBefore,
    GroupAfter,
}

/// A line of the table.
#[derive(Clone, Copy, Debug)]
pub enum Line<'a> {
    Head(Head<'a>),
    File { file: &'a File, going: bool },
}

/// The line over the files of a group: what they have in common.
#[derive(Clone, Copy, Debug)]
pub struct Head<'a> {
    pub first: &'a File,
    pub files: usize,
    /// The bytes that go free when one of them stays.
    pub spare: u64,
    pub going: usize,
}

/// What is chosen, and what there is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub groups: usize,
    pub files: usize,
    /// The bytes that go free when one of each group stays.
    pub spare: u64,
    pub going: usize,
    pub going_bytes: u64,
}

/// A line by what it is of: the head of a group, or a file at a place of the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    group: usize,
    file: Option<usize>,
}

#[derive(Debug)]
pub struct Table {
    chosen: Chosen,
    places: Places,
    by: By,
    lines: Vec<Spot>,
    /// The line the keys are on.
    current: Option<usize>,
    sums: Sums,
    /// Another number whenever a line looks otherwise, and whenever other lines show.
    look: u64,
    shape: u64,
}

/// The groups, and which of their files are to go. It is told in full to the worker that puts together
/// what a job is to do.
#[derive(Clone, Debug)]
pub struct Chosen {
    dups: Arc<Dups>,
    /// The number of the first file of each group, and one more than the last.
    firsts: Vec<usize>,
    going: Vec<bool>,
    /// No longer there.
    gone: Vec<bool>,
    /// Its disk has a trash.
    has_trash: Vec<bool>,
}

/// What a job is to do with what is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    Thin { act: DedupeAct, alike: Vec<Alike> },
    Move(Vec<TransferItem>),
}

impl Asked {
    pub fn is_empty(&self) -> bool {
        match self {
            Asked::Thin { alike, .. } => alike.is_empty(),
            Asked::Move(items) => items.is_empty(),
        }
    }
}

fn seen(file: &File) -> CreatedItem {
    CreatedItem {
        path: file.path.clone(),
        is_dir: false,
        size: file.size,
        // As a job has it, whose journal keeps no older time.
        modified: file.modified.filter(|at| *at >= SystemTime::UNIX_EPOCH),
        identity: file.identity.map(|(volume, file)| (volume.0, file.0)),
    }
}

fn volume_of(file: &File) -> Option<VolumeId> {
    file.identity.map(|(volume, _)| volume)
}

/// The files of a group that stay in the place of those that go: for a hard link one of each volume.
struct Keepers<'a> {
    act: DedupeAct,
    keepers: Vec<&'a File>,
}

impl<'a> Keepers<'a> {
    fn of(staying: impl Iterator<Item = &'a File>, act: DedupeAct) -> Keepers<'a> {
        let mut keepers: Vec<&File> = Vec::new();
        for file in staying {
            let is_new = match act {
                DedupeAct::Trash => keepers.is_empty(),
                DedupeAct::Link => {
                    let volume = volume_of(file);
                    volume.is_some() && keepers.iter().all(|keeper| volume_of(keeper) != volume)
                }
            };
            if is_new {
                keepers.push(file);
            }
        }
        Keepers { act, keepers }
    }

    fn keeper(&self, file: &File) -> Option<&'a File> {
        let mut keepers = self.keepers.iter().copied();
        match self.act {
            DedupeAct::Trash => keepers.next(),
            DedupeAct::Link => keepers.find(|keeper| volume_of(keeper) == volume_of(file)),
        }
    }
}

impl Chosen {
    fn new(dups: Arc<Dups>, trash: &dyn Fn(&VPath) -> bool) -> Chosen {
        let mut firsts = Vec::with_capacity(dups.groups.len() + 1);
        let mut has_trash = Vec::new();
        // One is asked about of each disk in each of the folders.
        let mut asked = HashMap::new();
        for group in &dups.groups {
            firsts.push(has_trash.len());
            has_trash.extend(group.files.iter().map(|file| {
                let folder = dups
                    .folders
                    .iter()
                    .position(|folder| file.path.starts_with(folder));
                let answer = asked.entry((folder, volume_of(file)));
                *answer.or_insert_with(|| trash(&file.path))
            }));
        }
        let files = has_trash.len();
        firsts.push(files);
        Chosen {
            dups,
            firsts,
            going: vec![false; files],
            gone: vec![false; files],
            has_trash,
        }
    }

    /// The files of group `group` that are there, each with its place in the group.
    fn files(&self, group: usize) -> impl Iterator<Item = (usize, &File)> {
        let first = self.firsts[group];
        let files = self.dups.groups[group].files.iter().enumerate();
        files.filter(move |(at, _)| !self.gone[first + at])
    }

    fn goes(&self, group: usize, file: usize) -> bool {
        self.going[self.firsts[group] + file]
    }

    fn staying(&self, group: usize) -> impl Iterator<Item = &File> {
        let files = self.files(group);
        files
            .filter(move |(at, _)| !self.goes(group, *at))
            .map(|(_, file)| file)
    }

    /// Those of them that are to go.
    fn going(&self, group: usize) -> impl Iterator<Item = (usize, &File)> {
        self.files(group)
            .filter(move |(at, _)| self.goes(group, *at))
    }

    /// The chosen files of group `group`, each with the file that stays in its place, or `None` when
    /// `act` cannot be done to it.
    fn pairs(&self, group: usize, act: DedupeAct) -> impl Iterator<Item = (&File, Option<&File>)> {
        let keepers = Keepers::of(self.staying(group), act);
        let first = self.firsts[group];
        self.going(group).map(move |(at, file)| {
            let can_go = self.has_trash[first + at];
            (file, keepers.keeper(file).filter(|_| can_go))
        })
    }

    /// How many of the chosen files `act` can be done to, how many bytes they have, and how many it
    /// cannot be done to.
    fn reach(&self, act: DedupeAct) -> (usize, u64, usize) {
        let (mut files, mut bytes, mut left) = (0, 0, 0);
        for group in 0..self.dups.groups.len() {
            for (file, keeper) in self.pairs(group, act) {
                if keeper.is_some() {
                    files += 1;
                    bytes += file.size;
                } else {
                    left += 1;
                }
            }
        }
        (files, bytes, left)
    }

    /// What the job is to do that does `act` to every chosen file it can be done to.
    pub fn thin(&self, act: DedupeAct) -> Asked {
        let mut alike: Vec<Alike> = Vec::new();
        for group in 0..self.dups.groups.len() {
            // Files on another disk have another keeper.
            let of_group = alike.len();
            for (file, keeper) in self.pairs(group, act) {
                let Some(keeper) = keeper else {
                    continue;
                };
                let same = alike[of_group..]
                    .iter_mut()
                    .find(|some| some.keep.path == keeper.path);
                if let Some(some) = same {
                    some.go.push(seen(file));
                } else {
                    alike.push(Alike {
                        keep: seen(keeper),
                        go: vec![seen(file)],
                    });
                }
            }
        }
        Asked::Thin { act, alike }
    }

    /// The chosen files, each with where it is once it is in the folder `to`; `None` for one that is there
    /// already.
    fn ways_to(&self, to: &VPath) -> impl Iterator<Item = (&File, Option<VPath>)> {
        let groups = 0..self.dups.groups.len();
        let going = groups.flat_map(|group| self.going(group));
        going.map(move |(_, file)| {
            let is_there = file.path.parent().as_ref() == Some(to);
            let target = file.path.file_name().filter(|_| !is_there);
            (file, target.and_then(|name| to.join(name).ok()))
        })
    }

    /// The chosen files that are not in the folder `to` yet, on their way there.
    pub fn moves(&self, to: &VPath) -> Asked {
        let items = self.ways_to(to).filter_map(|(file, target)| {
            Some(TransferItem {
                source: file.path.clone(),
                target: target?,
            })
        });
        Asked::Move(items.collect())
    }
}

impl Table {
    /// The table of `dups`, which were found by `by`; `trash` says whether the disk of a file has one. It
    /// goes over every file: not for the thread of the windows.
    pub fn new(dups: Dups, by: By, trash: &dyn Fn(&VPath) -> bool) -> Table {
        let mut table = Table {
            chosen: Chosen::new(Arc::new(dups), trash),
            places: Places::default(),
            by,
            lines: Vec::new(),
            current: None,
            sums: Sums::default(),
            look: 0,
            shape: 0,
        };
        table.lay();
        table
    }

    pub fn by(&self) -> By {
        self.by
    }

    pub fn dups(&self) -> &Dups {
        &self.chosen.dups
    }

    pub fn chosen(&self) -> &Chosen {
        &self.chosen
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// How the lines look, and which lines there are ([`Table::look`], [`Table::shape`]).
    pub fn looks(&self) -> (u64, u64) {
        (self.shape, self.look)
    }

    pub fn sums(&self) -> Sums {
        self.sums
    }

    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// The file the keys are on, or the first of the group whose head they are on.
    pub fn current_file(&self) -> Option<&File> {
        match self.line(self.current?)? {
            Line::Head(head) => Some(head.first),
            Line::File { file, .. } => Some(file),
        }
    }

    pub fn line(&self, line: usize) -> Option<Line<'_>> {
        let spot = *self.lines.get(line)?;
        let group = &self.chosen.dups.groups[spot.group];
        if let Some(file) = spot.file {
            return Some(Line::File {
                file: &group.files[file],
                going: self.chosen.goes(spot.group, file),
            });
        }
        let first = self.chosen.files(spot.group).next()?.1;
        Some(Line::Head(Head {
            first,
            files: self.chosen.files(spot.group).count(),
            spare: self.spare(spot.group),
            going: self.chosen.going(spot.group).count(),
        }))
    }

    /// The bytes that go free when the largest of group `group` stays.
    fn spare(&self, group: usize) -> u64 {
        let sizes = self.chosen.files(group).map(|(_, file)| file.size);
        let (sum, most) = sizes.fold((0, 0), |(sum, most), size| (sum + size, size.max(most)));
        sum - most
    }

    /// Puts the lines together anew. The keys stay on what they were on, or where that was; when there was
    /// nothing, they are on the first line.
    fn lay(&mut self) {
        let was = self.current.and_then(|line| self.lines.get(line).copied());
        let mut lines = Vec::new();
        for group in 0..self.chosen.dups.groups.len() {
            let first = self.chosen.firsts[group];
            let there: Vec<usize> = self.chosen.files(group).map(|(at, _)| at).collect();
            if there.len() < 2 {
                // One alone is no duplicate.
                for at in there {
                    self.chosen.going[first + at] = false;
                }
                continue;
            }
            if there.iter().all(|at| self.chosen.going[first + at]) {
                self.chosen.going[first + there[0]] = false;
            }
            lines.push(Spot { group, file: None });
            lines.extend(there.into_iter().map(|at| Spot {
                group,
                file: Some(at),
            }));
        }
        self.lines = lines;
        self.current = self.lines.len().checked_sub(1).map(|last| {
            let same = was.and_then(|was| self.lines.iter().position(|spot| *spot == was));
            same.unwrap_or(self.current.unwrap_or(0).min(last))
        });
        self.shape += 1;
        self.sum();
    }

    fn sum(&mut self) {
        let mut sums = Sums::default();
        for spot in &self.lines {
            let Some(file) = spot.file else {
                sums.groups += 1;
                sums.spare += self.spare(spot.group);
                continue;
            };
            sums.files += 1;
            if self.chosen.goes(spot.group, file) {
                sums.going += 1;
                sums.going_bytes += self.chosen.dups.groups[spot.group].files[file].size;
            }
        }
        self.sums = sums;
        self.look += 1;
    }

    /// The pointer pressed line `line`.
    pub fn go_to(&mut self, line: usize) {
        if line < self.lines.len() && self.current != Some(line) {
            self.current = Some(line);
        }
    }

    /// The keys go `way`; `page` lines show at a time.
    pub fn go(&mut self, way: Way, page: usize) {
        let Some(last) = self.lines.len().checked_sub(1) else {
            return;
        };
        let at = self.current.unwrap_or(0);
        let is_head = |line: &usize| self.lines[*line].file.is_none();
        let to = match way {
            Way::Up => at.saturating_sub(1),
            Way::Down => at + 1,
            Way::PageUp => at.saturating_sub(page),
            Way::PageDown => at + page,
            Way::Top => 0,
            Way::Bottom => last,
            Way::GroupBefore => (0..at).rev().find(is_head).unwrap_or(0),
            Way::GroupAfter => (at + 1..=last).find(is_head).unwrap_or(last),
        };
        self.current = Some(to.min(last));
    }

    /// The box of line `line` is pressed: the file goes, or stays after all. That of a group lets all of
    /// them stay, or all but the first go. Whether it was done: the last one stays.
    pub fn toggle(&mut self, line: usize) -> bool {
        let Some(spot) = self.lines.get(line).copied() else {
            return false;
        };
        let (group, first) = (spot.group, self.chosen.firsts[spot.group]);
        if let Some(file) = spot.file {
            let goes = self.chosen.goes(group, file);
            if !goes && self.chosen.staying(group).count() < 2 {
                return false;
            }
            self.chosen.going[first + file] = !goes;
        } else {
            let some_go = self.chosen.going(group).next().is_some();
            let there: Vec<usize> = self.chosen.files(group).map(|(at, _)| at).collect();
            for (place, at) in there.into_iter().enumerate() {
                self.chosen.going[first + at] = !some_go && place > 0;
            }
        }
        self.sum();
        true
    }

    /// Of the group of line `line` nothing but its file stays.
    pub fn keep_alone(&mut self, line: usize) {
        let Some(Spot {
            group,
            file: Some(file),
        }) = self.lines.get(line).copied()
        else {
            return;
        };
        let first = self.chosen.firsts[group];
        for at in 0..self.chosen.dups.groups[group].files.len() {
            self.chosen.going[first + at] = at != file && !self.chosen.gone[first + at];
        }
        self.sum();
    }

    /// Of each group only what `keep` says stays, where it says anything of it. How many files go then.
    pub fn keep(&mut self, keep: &Keep) -> usize {
        for group in 0..self.chosen.dups.groups.len() {
            let there: Vec<usize> = self.chosen.files(group).map(|(at, _)| at).collect();
            let all = &self.chosen.dups.groups[group];
            let goes = if there.len() == all.files.len() {
                pick(all, keep)
            } else {
                let files = there.iter().map(|at| all.files[*at].clone());
                let files = files.collect();
                pick(&Group { files }, keep)
            };
            let first = self.chosen.firsts[group];
            for (at, goes) in there.into_iter().zip(goes) {
                self.chosen.going[first + at] = goes;
            }
        }
        self.sum();
        self.sums.going
    }

    /// Every file stays.
    pub fn keep_all(&mut self) {
        self.chosen.going.fill(false);
        self.sum();
    }

    /// How many of the chosen files can be hard links or go to the trash, their bytes, and how many
    /// cannot. It goes over every file.
    pub fn reach(&self, act: DedupeAct) -> (usize, u64, usize) {
        self.chosen.reach(act)
    }

    /// The same for a move to the folder `to`: those that are there already stay.
    pub fn reach_to(&self, to: &VPath) -> (usize, u64, usize) {
        let ways = self.chosen.ways_to(to);
        ways.fold((0, 0, 0), |(files, bytes, left), (file, target)| {
            if target.is_some() {
                (files + 1, bytes + file.size, left)
            } else {
                (files, bytes, left + 1)
            }
        })
    }

    /// A job ended: what it took away is no longer in the table, and what it brought back is again. Whether
    /// any of it is of the table.
    pub fn follow(&mut self, report: &JobReport) -> bool {
        let files = self.chosen.dups.groups.iter();
        let files = files.flat_map(|group| &group.files);
        let mut touched = Vec::new();
        if let Some(record) = &report.undo {
            touched = self.places.follow(&files, record);
        }
        if let Some(passed) = passed_over(report) {
            for (number, file) in files.enumerate() {
                if self.places.is_there(number) && passed.contains(&file.path) {
                    self.places.lose(number, &file.path);
                    touched.push(number);
                }
            }
        }
        let mut changed = false;
        for number in touched {
            let gone = !self.places.is_there(number);
            changed |= std::mem::replace(&mut self.chosen.gone[number], gone) != gone;
            self.chosen.going[number] &= !gone;
        }
        if changed {
            self.lay();
        }
        changed
    }
}

/// The files that a job was to take away and found gone, or a hard link already: it says of them only how
/// many there were. `None` when there were none, or when it did not come to each of its files.
fn passed_over(report: &JobReport) -> Option<HashSet<&VPath>> {
    let JobSpec::Dedupe(spec) = &report.spec else {
        return None;
    };
    let mut asked: HashSet<&VPath> = spec
        .alike
        .iter()
        .flat_map(|alike| &alike.go)
        .map(|go| &go.path)
        .collect();
    let failed = report.failures.len() as u64;
    let came_to = report.done.files + report.skipped + failed;
    if report.skipped == 0 || came_to != asked.len() as u64 {
        return None;
    }
    for failure in &report.failures {
        asked.remove(failure.source.as_ref()?);
    }
    Some(asked)
}
