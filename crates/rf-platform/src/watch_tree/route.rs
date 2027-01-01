//! What the systems tell of a tree, made into [`TreeEvent`]s: the same on every OS, so that the tests of
//! it run everywhere.

#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "each system tells it in its own way; all are tested on every system"
    )
)]

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use rf_core::VPath;
use unicode_normalization::UnicodeNormalization;

use super::{TreeEvent, TreeMark};

/// What `ReadDirectoryChangesW` says of a name (`FILE_ACTION_*`).
pub(super) mod action {
    pub const ADDED: u32 = 1;
    pub const OLD_NAME: u32 = 4;
    pub const NEW_NAME: u32 = 5;
}

/// What `FSEvents` says of a path (`kFSEventStreamEventFlag*`).
pub(super) mod flag {
    pub const MUST_SCAN_BELOW: u32 = 0x1;
    pub const USER_DROPPED: u32 = 0x2;
    pub const KERNEL_DROPPED: u32 = 0x4;
    pub const IDS_WRAPPED: u32 = 0x8;
    pub const HISTORY_DONE: u32 = 0x10;
    pub const ROOT_CHANGED: u32 = 0x20;
    pub const MOUNT: u32 = 0x40;
    pub const UNMOUNT: u32 = 0x80;
    pub const RENAMED: u32 = 0x800;
    pub const CLONED: u32 = 0x40_0000;
    pub const IS_FOLDER: u32 = 0x2_0000;
    /// All that says what happened to an item: made, removed, its data about itself, renamed, written,
    /// what Finder keeps of it, its owner, its attributes, cloned.
    pub const ITEM: u32 = 0xFF00 | CLONED;
}

/// What a stream of `FSEvents` is asked for (`kFSEventStreamCreateFlag*`).
pub(super) mod asked {
    /// An event when the watched folder itself goes.
    pub const WATCH_ROOT: u32 = 0x4;
    /// An event for each item, and not for the folder it is in.
    pub const FILE_EVENTS: u32 = 0x10;
    /// All that is kept in one piece with the event that the stream begins at, also what has a lower
    /// number.
    pub const FULL_HISTORY: u32 = 0x80;
}

/// Where the folder of the users is by its other path, in the volume that macOS keeps apart.
const DATA: &str = "/System/Volumes/Data";

/// The watched folder, and what of it is told.
#[derive(Debug)]
pub(super) struct Route {
    /// As the one who watches writes it.
    root: PathBuf,
    /// As the system tells it.
    real: PathBuf,
    left_out: Vec<LeftOut>,
}

/// A folder that nothing is told of.
#[derive(Debug)]
pub(super) struct LeftOut {
    /// Below the root.
    pub(super) below: PathBuf,
    names: Vec<String>,
}

/// An event of `FSEvents`.
#[derive(Debug)]
pub(super) struct Told {
    pub(super) path: PathBuf,
    pub(super) flags: u32,
    pub(super) id: u64,
}

impl Route {
    /// What of `leave_out` is not in the folder does not matter.
    pub(super) fn new(root: PathBuf, real: &Path, leave_out: Vec<PathBuf>) -> Route {
        let real = without_data(real);
        // Who watches writes them as the root, or as the system does.
        let tops = [folded(&root), folded(&real)];
        let left_out = leave_out.into_iter().filter_map(|folder| {
            let names = folded(&without_data(&folder));
            let names = tops.iter().find_map(|top| names.strip_prefix(&top[..]))?;
            let parts: Vec<Component<'_>> = folder.components().collect();
            Some(LeftOut {
                below: parts[parts.len().checked_sub(names.len())?..]
                    .iter()
                    .collect(),
                names: names.to_vec(),
            })
        });
        let left_out = left_out.collect();
        Route {
            root,
            real,
            left_out,
        }
    }

    /// The watched folder as the system tells it.
    pub(super) fn real(&self) -> &Path {
        &self.real
    }

    pub(super) fn left_out(&self) -> &[LeftOut] {
        &self.left_out
    }

    /// The events of one buffer of `ReadDirectoryChangesW`: what it says of each name, below the root.
    /// `is_folder` looks at such a name.
    ///
    /// A move to another folder comes as the old name that went and the new one that appeared, and says
    /// nothing of what is in a folder that was moved. A name that appeared is looked at for that: it may
    /// be one that was known, as another folder.
    pub(super) fn of_records(
        &self,
        records: Vec<(u32, PathBuf)>,
        is_folder: &mut dyn FnMut(&Path) -> bool,
    ) -> Vec<TreeEvent> {
        let mut events = Vec::with_capacity(records.len());
        let mut appeared = |name: &Path, events: &mut Vec<TreeEvent>| {
            events.push(TreeEvent::Changed(self.shown(name)));
            if is_folder(name) {
                events.push(TreeEvent::Below(self.shown(name)));
            }
        };
        let mut records = records.into_iter().peekable();
        while let Some((what, name)) = records.next() {
            let new_name = if what == action::OLD_NAME {
                records.next_if(|(next, _)| *next == action::NEW_NAME)
            } else {
                None
            };
            let is_told = !self.leaves_out(&name);
            match new_name {
                Some((_, to)) => match (is_told, !self.leaves_out(&to)) {
                    (true, true) => events.push(TreeEvent::Renamed {
                        from: self.shown(&name),
                        to: self.shown(&to),
                    }),
                    (true, false) => events.push(TreeEvent::Changed(self.shown(&name))),
                    (false, true) => appeared(&to, &mut events),
                    (false, false) => {}
                },
                None if !is_told => {}
                None if [action::ADDED, action::NEW_NAME].contains(&what) => {
                    appeared(&name, &mut events);
                }
                None => events.push(TreeEvent::Changed(self.shown(&name))),
            }
        }
        // One write to a file is often told as several.
        events.dedup();
        events
    }

    /// The events of one call of `FSEvents`. `is_there` looks whether the watched folder is where it was.
    pub(super) fn of_stream(
        &self,
        told: &[Told],
        is_there: &mut dyn FnMut() -> bool,
    ) -> Vec<TreeEvent> {
        let mut events = Vec::with_capacity(told.len());
        for Told { path, flags, .. } in told {
            let says = |flag: u32| flags & flag != 0;
            let below = self.below(path);
            let is_root = below
                .as_ref()
                .is_some_and(|name| name.as_os_str().is_empty());
            if says(flag::HISTORY_DONE) {
                events.push(TreeEvent::CaughtUp);
            } else if says(flag::ROOT_CHANGED) || is_root && says(flag::MOUNT | flag::UNMOUNT) {
                if !is_there() {
                    events.push(TreeEvent::Ended);
                    break;
                }
                events.push(TreeEvent::Lost);
            } else if says(flag::USER_DROPPED | flag::KERNEL_DROPPED | flag::IDS_WRAPPED) {
                events.push(TreeEvent::Lost);
            } else if let Some(name) = below {
                self.of_item(&name, *flags, &mut events);
            } else if says(flag::MUST_SCAN_BELOW) && self.real.starts_with(without_data(path)) {
                events.push(TreeEvent::Lost);
            }
        }
        events.dedup();
        events
    }

    /// What the `flags` say of the item `name`, below the root.
    fn of_item(&self, name: &Path, flags: u32, events: &mut Vec<TreeEvent>) {
        if self.leaves_out(name) {
            return;
        }
        // Without a word of an item, something in the folder changed. What is mounted, or is not any
        // more, has its own there.
        let is_all = flags & (flag::MUST_SCAN_BELOW | flag::MOUNT | flag::UNMOUNT) != 0;
        if is_all || flags & flag::ITEM == 0 {
            events.push(if name.as_os_str().is_empty() {
                TreeEvent::Lost
            } else {
                TreeEvent::Below(self.shown(name))
            });
            return;
        }
        events.push(TreeEvent::Changed(self.shown(name)));
        let is_folder = flags & flag::IS_FOLDER != 0;
        if is_folder && flags & (flag::RENAMED | flag::CLONED) != 0 {
            events.push(TreeEvent::Below(self.shown(name)));
        }
    }

    /// A name below the root, as the one who watches writes it.
    fn shown(&self, name: &Path) -> PathBuf {
        if name.as_os_str().is_empty() {
            // `join` would put a slash at its end.
            return self.root.clone();
        }
        self.root.join(name)
    }

    /// What the system's `path` is below the root; `None` for one that is not in it.
    fn below(&self, path: &Path) -> Option<PathBuf> {
        let path = without_data(path);
        [&self.real, &self.root]
            .iter()
            .find_map(|top| path.strip_prefix(top).ok())
            .map(Path::to_path_buf)
    }

    /// Whether `name`, below the root, is a folder that nothing is told of, or in one.
    fn leaves_out(&self, name: &Path) -> bool {
        if self.left_out.is_empty() {
            return false;
        }
        let names = names(name);
        self.left_out
            .iter()
            .any(|folder| names.starts_with(&folder.names))
    }
}

/// How far the history of `FSEvents` is told.
#[derive(Debug)]
pub(super) struct Marks {
    /// `None` for a volume that keeps no history.
    journal: Option<[u8; 16]>,
    /// Nothing at or before this one is to be told again.
    reached: u64,
    /// The last one that was told at all.
    seen: u64,
    /// The history has been told. Until then it may come in any order, and only its beginning is sure.
    caught_up: bool,
}

impl Marks {
    /// From `since` on, if it is of this `journal`, where `now` is the last number that was given; else
    /// from now on, and then the `bool` says that what was before is lost.
    pub(super) fn new(
        since: Option<TreeMark>,
        journal: Option<[u8; 16]>,
        now: u64,
    ) -> (Marks, bool) {
        let fits = since.filter(|since| Some(since.journal) == journal && since.event <= now);
        let marks = Marks {
            journal,
            reached: fits.map_or(now, |since| since.event),
            seen: fits.map_or(now, |since| since.event),
            caught_up: fits.is_none(),
        };
        (marks, since.is_some() && fits.is_none())
    }

    /// The number after which the system is to begin.
    pub(super) fn from(&self) -> u64 {
        self.reached
    }

    /// What the stream that begins there is asked for.
    ///
    /// The system keeps the history in pieces. Of the one that the mark is in it leaves out what has a
    /// lower number, which may be something that came after the mark: whoever goes on asks for all of it.
    /// What is told again by that does no harm, and [`Marks::take`] does not go back for it.
    pub(super) fn flags(&self) -> u32 {
        let of_items = asked::WATCH_ROOT | asked::FILE_EVENTS;
        if self.caught_up {
            of_items
        } else {
            of_items | asked::FULL_HISTORY
        }
    }

    /// Where a later watch goes on from.
    pub(super) fn now(&self) -> Option<TreeMark> {
        let event = self.reached;
        self.journal.map(|journal| TreeMark { event, journal })
    }

    /// Counts a batch as told.
    pub(super) fn take(&mut self, told: &[Told]) {
        for Told { flags, id, .. } in told {
            if flags & flag::IDS_WRAPPED != 0 {
                // They begin at 1 again, and those before say nothing any more.
                (self.reached, self.seen) = (*id, *id);
            } else if flags & flag::HISTORY_DONE != 0 {
                self.caught_up = true;
            } else if flags & flag::ROOT_CHANGED == 0 {
                self.seen = self.seen.max(*id);
            }
        }
        if self.caught_up {
            self.reached = self.seen;
        }
    }
}

/// The path as the users see it: macOS has another one for all that is not the system's.
fn without_data(path: &Path) -> PathBuf {
    path.strip_prefix(DATA)
        .map_or_else(|_| path.to_path_buf(), |rest| Path::new("/").join(rest))
}

/// The names in `path`, as [`names`] gives them, with the drive that it begins with.
fn folded(path: &Path) -> Vec<String> {
    // Without the mark of a long path, which is no drive.
    let plain = VPath::local(path).ok();
    names(plain.as_ref().and_then(VPath::as_local).unwrap_or(path))
}

/// Each name in `path` as the disks of Windows and macOS compare it: of two that are one to them it makes
/// one, and at worst it does of two that are not.
fn names(path: &Path) -> Vec<String> {
    let fold = |name: &OsStr| {
        name.to_string_lossy()
            .nfc()
            .collect::<String>()
            .to_lowercase()
    };
    let parts = path
        .components()
        .filter(|part| !matches!(part, Component::RootDir | Component::CurDir));
    parts.map(|part| fold(part.as_os_str())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOURNAL: [u8; 16] = [3; 16];

    /// The watched folder, in the spelling of this system.
    fn root() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"D:\top" } else { "/top" })
    }

    fn at(below: &str) -> PathBuf {
        below
            .split('/')
            .fold(root(), |folder, name| folder.join(name))
    }

    /// A name below the root, as the system writes it.
    fn below(path: &str) -> PathBuf {
        path.split('/').collect()
    }

    fn route(leave_out: &[&str]) -> Route {
        let leave_out = leave_out.iter().map(|folder| at(folder)).collect();
        Route::new(root(), &root(), leave_out)
    }

    fn changed(path: &str) -> TreeEvent {
        TreeEvent::Changed(at(path))
    }

    fn all_below(path: &str) -> TreeEvent {
        TreeEvent::Below(at(path))
    }

    const REMOVED: u32 = 2;
    const MODIFIED: u32 = 3;

    /// Of these records, where what is named `folder…` is a folder.
    fn of_records(route: &Route, records: &[(u32, &str)]) -> Vec<TreeEvent> {
        let records = records.iter().map(|&(what, name)| (what, below(name)));
        route.of_records(records.collect(), &mut |path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("folder")
        })
    }

    #[test]
    fn a_new_name_is_told_with_the_old_one() {
        let records = [(action::OLD_NAME, "a/old"), (action::NEW_NAME, "a/new")];
        let renamed = TreeEvent::Renamed {
            from: at("a/old"),
            to: at("a/new"),
        };
        assert_eq!(of_records(&route(&[]), &records), [renamed]);
        // A half of it is each in the buffer that it was cut into.
        assert_eq!(of_records(&route(&[]), &records[..1]), [changed("a/old")]);
        assert_eq!(of_records(&route(&[]), &records[1..]), [changed("a/new")]);
    }

    /// A folder that was moved here brings all that is in it, which nobody tells.
    #[test]
    fn a_folder_that_appears_is_looked_through() {
        let records = [
            (REMOVED, "a/folder"),
            (action::ADDED, "b/folder"),
            (MODIFIED, "b/folder"),
            (action::ADDED, "b/file"),
        ];
        let events = [
            changed("a/folder"),
            changed("b/folder"),
            all_below("b/folder"),
            changed("b/folder"),
            changed("b/file"),
        ];
        assert_eq!(of_records(&route(&[]), &records), events);
    }

    #[test]
    fn a_file_that_is_written_to_is_told_once_in_a_row() {
        let records = [
            (action::ADDED, "a"),
            (MODIFIED, "a"),
            (MODIFIED, "a"),
            (MODIFIED, "b"),
            (MODIFIED, "a"),
        ];
        let events = [changed("a"), changed("b"), changed("a")];
        assert_eq!(of_records(&route(&[]), &records), events);
    }

    #[test]
    fn nothing_in_a_folder_that_is_left_out_is_told() {
        let route = route(&["cache", "a/node_modules"]);
        let records = [
            (MODIFIED, "cache"),
            (action::ADDED, "cache/folder"),
            (MODIFIED, "cache/deep/er"),
            (MODIFIED, "Cache/x"),
            (action::ADDED, "a/node_modules"),
            (action::OLD_NAME, "cache/1"),
            (action::NEW_NAME, "cache/2"),
            (MODIFIED, "cached"),
            (MODIFIED, "a/b/node_modules"),
        ];
        let events = [changed("cached"), changed("a/b/node_modules")];
        assert_eq!(of_records(&route, &records), events);
    }

    /// Windows pairs only the names of one folder: this is the folder itself that gets a name that is
    /// left out, or had one.
    #[test]
    fn what_comes_out_of_there_appears_and_what_goes_in_is_gone() {
        let route = route(&["bin"]);
        let in_it = [(action::OLD_NAME, "folder"), (action::NEW_NAME, "bin")];
        assert_eq!(of_records(&route, &in_it), [changed("folder")]);
        let out = [(action::OLD_NAME, "bin"), (action::NEW_NAME, "folder")];
        let events = [changed("folder"), all_below("folder")];
        assert_eq!(of_records(&route, &out), events);
    }

    /// macOS writes a name as it was made, in parts or not.
    #[test]
    fn a_folder_that_is_left_out_is_known_in_every_spelling() {
        let route = route(&["R\u{e9}sum\u{e9}"]);
        let records = [(MODIFIED, "re\u{301}sume\u{301}/a"), (MODIFIED, "resume/a")];
        assert_eq!(of_records(&route, &records), [changed("resume/a")]);
    }

    #[test]
    fn a_folder_outside_leaves_nothing_out() {
        let other = if cfg!(windows) {
            r"E:\top\a"
        } else {
            "/other/a"
        };
        let route = Route::new(root(), &root(), vec![PathBuf::from(other)]);
        assert!(route.left_out().is_empty());
        assert_eq!(of_records(&route, &[(MODIFIED, "a")]), [changed("a")]);
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_can_be_left_out_by_its_long_path() {
        let left_out = vec![PathBuf::from(r"\\?\d:\Top\a")];
        let route = Route::new(root(), &root(), left_out);
        assert_eq!(of_records(&route, &[(MODIFIED, r"a/b")]), []);
    }

    fn told(path: &str, flags: u32) -> Told {
        let path = if path.is_empty() { root() } else { at(path) };
        Told { path, flags, id: 1 }
    }

    fn of_stream(route: &Route, told: &[Told]) -> Vec<TreeEvent> {
        route.of_stream(told, &mut || true)
    }

    #[test]
    fn what_fsevents_says_of_an_item_is_told() {
        const CREATED: u32 = 0x100;
        const REMOVED: u32 = 0x200;
        const MODIFIED: u32 = 0x1000;
        const IS_FILE: u32 = 0x1_0000;

        let route = route(&["cache"]);
        for (flags, events) in [
            (CREATED | IS_FILE, vec![changed("a/b")]),
            (REMOVED | IS_FILE, vec![changed("a/b")]),
            (MODIFIED | CREATED | IS_FILE, vec![changed("a/b")]),
            (CREATED | flag::IS_FOLDER, vec![changed("a/b")]),
            (flag::RENAMED | IS_FILE, vec![changed("a/b")]),
            // It brings what is in it, as does a folder that was cloned.
            (
                flag::RENAMED | flag::IS_FOLDER,
                vec![changed("a/b"), all_below("a/b")],
            ),
            (
                flag::CLONED | flag::IS_FOLDER,
                vec![changed("a/b"), all_below("a/b")],
            ),
            (flag::MUST_SCAN_BELOW, vec![all_below("a/b")]),
            // Something in it changed, and nobody says what.
            (0, vec![all_below("a/b")]),
            (flag::MOUNT, vec![all_below("a/b")]),
            (flag::UNMOUNT, vec![all_below("a/b")]),
            (
                flag::MUST_SCAN_BELOW | flag::USER_DROPPED,
                vec![TreeEvent::Lost],
            ),
            (
                flag::MUST_SCAN_BELOW | flag::KERNEL_DROPPED,
                vec![TreeEvent::Lost],
            ),
            (flag::IDS_WRAPPED, vec![TreeEvent::Lost]),
            (flag::HISTORY_DONE, vec![TreeEvent::CaughtUp]),
        ] {
            assert_eq!(
                of_stream(&route, &[told("a/b", flags)]),
                events,
                "{flags:x}"
            );
            let left_out = of_stream(&route, &[told("cache/b", flags)]);
            let of_all = |event: &TreeEvent| matches!(event, TreeEvent::Lost | TreeEvent::CaughtUp);
            assert!(left_out.iter().all(of_all), "{flags:x}");
        }
    }

    #[test]
    fn what_was_lost_at_the_top_or_above_is_all() {
        let route = route(&[]);
        let above = Told {
            path: root().parent().unwrap().to_path_buf(),
            flags: flag::MUST_SCAN_BELOW,
            id: 1,
        };
        assert_eq!(of_stream(&route, &[above]), [TreeEvent::Lost]);
        for flags in [flag::MUST_SCAN_BELOW, 0] {
            assert_eq!(of_stream(&route, &[told("", flags)]), [TreeEvent::Lost]);
        }
        // Beside it nothing matters.
        let beside = Told {
            path: root().with_file_name("other"),
            flags: 0x100,
            id: 1,
        };
        assert_eq!(of_stream(&route, &[beside]), []);
    }

    #[test]
    fn a_folder_that_went_ends_the_watch() {
        let route = route(&[]);
        let moved = [
            told("a", 0x100),
            told("", flag::ROOT_CHANGED),
            told("b", 0x100),
        ];
        let events = route.of_stream(&moved, &mut || false);
        assert_eq!(events, [changed("a"), TreeEvent::Ended]);
        // A folder above has got another name, and its old one again.
        let events = route.of_stream(&moved, &mut || true);
        assert_eq!(events, [changed("a"), TreeEvent::Lost, changed("b")]);
        let unmounted = [told("", flag::UNMOUNT)];
        let events = route.of_stream(&unmounted, &mut || false);
        assert_eq!(events, [TreeEvent::Ended]);
    }

    /// Of a folder behind a link (`/tmp`), and of one that is told by its path in the other volume.
    #[test]
    fn a_path_is_told_as_the_one_who_watches_writes_it() {
        let real = Path::new("/private/tmp/x");
        let left_out = vec![PathBuf::from("/tmp/x/out"), PathBuf::from(real).join("no")];
        let route = Route::new(PathBuf::from("/tmp/x"), real, left_out);
        assert_eq!(route.real(), real);
        let left_out = route.left_out().iter().map(|folder| &folder.below);
        assert!(left_out.eq([Path::new("out"), Path::new("no")]));
        let told = |path: &str| {
            let told = Told {
                path: PathBuf::from(path),
                flags: 0x100,
                id: 1,
            };
            of_stream(&route, &[told])
        };
        let a = [TreeEvent::Changed(PathBuf::from("/tmp/x/a"))];
        assert_eq!(told("/private/tmp/x/a"), a);
        assert_eq!(told("/System/Volumes/Data/private/tmp/x/a"), a);
        assert_eq!(told("/tmp/x/a"), a);
        assert_eq!(told("/private/tmp/x/out/a"), []);
        assert_eq!(told("/private/tmp/x/no/a"), []);
    }

    fn mark(event: u64) -> TreeMark {
        let journal = JOURNAL;
        TreeMark { event, journal }
    }

    fn batch(ids: &[(u64, u32)]) -> Vec<Told> {
        let told = ids.iter().map(|&(id, flags)| Told {
            path: root(),
            flags,
            id,
        });
        told.collect()
    }

    #[test]
    fn a_mark_is_the_last_number_of_what_was_told() {
        let (mut marks, lost) = Marks::new(None, Some(JOURNAL), 10);
        assert_eq!(
            (marks.from(), marks.now(), lost),
            (10, Some(mark(10)), false)
        );
        marks.take(&batch(&[(12, 0x100), (11, 0x100)]));
        assert_eq!(marks.now(), Some(mark(12)));
        // What the system says of itself has a number of no event.
        marks.take(&batch(&[
            (0, flag::ROOT_CHANGED),
            (99, flag::HISTORY_DONE),
            (13, 0x100),
        ]));
        assert_eq!(marks.now(), Some(mark(13)));
        marks.take(&batch(&[(5, 0x100)]));
        assert_eq!(marks.now(), Some(mark(13)));
    }

    /// The history need not come in the order of its numbers: a mark in the midst of it could leave out
    /// what comes after it.
    #[test]
    fn until_it_has_caught_up_the_mark_stays() {
        let (mut marks, lost) = Marks::new(Some(mark(5)), Some(JOURNAL), 10);
        assert_eq!((marks.from(), lost), (5, false));
        marks.take(&batch(&[(9, 0x100)]));
        assert_eq!(marks.now(), Some(mark(5)));
        marks.take(&batch(&[(7, 0x100), (10, flag::HISTORY_DONE)]));
        assert_eq!(marks.now(), Some(mark(9)));
        marks.take(&batch(&[(11, 0x100)]));
        assert_eq!(marks.now(), Some(mark(11)));
    }

    /// The system may leave out some of what came after the mark, unless it is asked for all.
    #[test]
    fn a_watch_that_goes_on_asks_for_all_of_the_history() {
        let of_items = asked::WATCH_ROOT | asked::FILE_EVENTS;
        let (marks, _) = Marks::new(Some(mark(5)), Some(JOURNAL), 10);
        assert_eq!(marks.flags(), of_items | asked::FULL_HISTORY);
        // One that begins now has no use for what was before.
        let (marks, _) = Marks::new(None, Some(JOURNAL), 10);
        assert_eq!(marks.flags(), of_items);
        let (marks, lost) = Marks::new(Some(mark(11)), Some(JOURNAL), 10);
        assert_eq!((marks.flags(), lost), (of_items, true));
    }

    /// All of the history has some that was before the mark too.
    #[test]
    fn what_was_before_the_mark_does_not_bring_it_back() {
        let (mut marks, _) = Marks::new(Some(mark(5)), Some(JOURNAL), 10);
        marks.take(&batch(&[(3, 0x100), (4, 0x100)]));
        assert_eq!(marks.now(), Some(mark(5)));
        marks.take(&batch(&[(2, 0x100), (10, flag::HISTORY_DONE)]));
        assert_eq!(marks.now(), Some(mark(5)));
    }

    #[test]
    fn a_mark_of_another_history_is_lost() {
        let other = TreeMark {
            event: 5,
            journal: [4; 16],
        };
        for since in [Some(other), Some(mark(11)), Some(mark(u64::MAX))] {
            let (marks, lost) = Marks::new(since, Some(JOURNAL), 10);
            assert_eq!(
                (marks.from(), marks.now(), lost),
                (10, Some(mark(10)), true)
            );
        }
        let (marks, lost) = Marks::new(Some(mark(5)), None, 10);
        assert_eq!((marks.from(), marks.now(), lost), (10, None, true));
    }

    #[test]
    fn numbers_that_begin_anew_are_followed() {
        let (mut marks, _) = Marks::new(None, Some(JOURNAL), u64::MAX - 1);
        marks.take(&batch(&[(u64::MAX, 0x100), (1, flag::IDS_WRAPPED)]));
        marks.take(&batch(&[(2, 0x100)]));
        assert_eq!(marks.now(), Some(mark(2)));
    }
}
