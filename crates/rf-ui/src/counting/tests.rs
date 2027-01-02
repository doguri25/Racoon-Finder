//! Counting, over folders and disks made up here. What takes long in the app is held at a [`Gate`] that
//! the test opens, so that none of them depends on how fast the machine is.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rf_core::{Attributes, Entry, EntryKind, Error, FileId, Scheme, VPath, VolumeId};
use rf_platform::{DiskId, Mount};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, Provider, ReadStream, RenameMode,
    Vfs, WatchHandle, WatchSink, WriteMode, WriteStream,
};

use super::desk::{Counted, Desk, Disks, Pace, Turn, Why};
use super::place::Seen;
use super::*;
use crate::properties::{MeasureItem, MeasureRequest, measure};
use crate::stickers::tests::measure::Times;

/// How long a test waits for what should come.
const WAIT: Duration = Duration::from_secs(20);
/// How long a test looks out for what should not come. Too short, it finds less, and never fails.
const QUIET: Duration = Duration::from_millis(50);
const LONG: Duration = Duration::from_secs(3600);

/// The folder `way`, whose first name is the disk it is on ([`Made`]).
pub(crate) fn at(way: &str) -> VPath {
    let top = std::env::temp_dir().join("counted");
    let path = way.split('/').fold(top, |path, name| path.join(name));
    VPath::local(path).expect("a local path")
}

/// Holds who comes to it until it is opened.
#[derive(Debug, Default)]
pub(crate) struct Gate {
    /// How many have come, and whether it is open.
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Gate {
    fn pass(&self) {
        let mut state = self.state.lock().expect("a gate");
        state.0 += 1;
        self.changed.notify_all();
        let wait = |state: &mut (usize, bool)| !state.1;
        drop(self.changed.wait_while(state, wait).expect("a gate"));
    }

    pub(crate) fn open(&self) {
        self.state.lock().expect("a gate").1 = true;
        self.changed.notify_all();
    }

    pub(crate) fn came(&self) -> usize {
        self.state.lock().expect("a gate").0
    }

    #[track_caller]
    pub(crate) fn wait_for(&self) {
        let state = self.state.lock().expect("a gate");
        let none = |state: &mut (usize, bool)| state.0 == 0;
        let (_state, late) = self
            .changed
            .wait_timeout_while(state, WAIT, none)
            .expect("a gate");
        assert!(!late.timed_out(), "nobody came");
    }
}

/// Which of `gates` somebody came to first.
#[track_caller]
fn first_of(gates: [&Gate; 2]) -> usize {
    let since = Instant::now();
    loop {
        if let Some(first) = gates.iter().position(|gate| gate.came() > 0) {
            return first;
        }
        assert!(since.elapsed() < WAIT, "nobody came");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Folders in memory, listed two items at a time. One named `locked` cannot be listed. A link leads to
/// what is below it, as a volume of Windows does that is mounted in a folder and has no other name.
#[derive(Debug, Default)]
pub(crate) struct Memory {
    items: BTreeMap<VPath, Entry>,
    /// The folders that were listed, in order.
    listed: Mutex<Vec<VPath>>,
    /// What holds the list of a folder.
    gates: Mutex<HashMap<VPath, Arc<Gate>>>,
    /// How many lists are read now, and the most there were at once.
    reading: Mutex<(usize, usize)>,
    /// That of the disk they are on.
    pub(crate) space: Option<DiskSpace>,
    /// A folder, and where it is without the links that lead there.
    pub(crate) leads: Option<(VPath, VPath)>,
    /// The volumes that say which they are, by their top folders.
    mounts: Mutex<BTreeMap<VPath, Mount>>,
    /// The folders whose volume was asked for, in order.
    sought: Mutex<Vec<VPath>>,
}

impl Memory {
    /// The files `files` with their sizes, and the folders they are in; a way that ends in `/` is a
    /// folder.
    pub(crate) fn of(files: &[(&str, u64)]) -> Memory {
        let mut memory = Memory::default();
        for (way, size) in files {
            let way = way.trim_end_matches('/');
            let is_file = !files
                .iter()
                .any(|(one, _)| one.strip_suffix('/') == Some(way));
            for (end, _) in way.match_indices('/') {
                memory.add(&way[..end], EntryKind::Dir, 0);
            }
            let kind = if is_file {
                EntryKind::File
            } else {
                EntryKind::Dir
            };
            memory.add(way, kind, *size);
        }
        memory
    }

    fn add(&mut self, way: &str, kind: EntryKind, size: u64) {
        self.put(at(way), kind, size);
    }

    /// Adds an item whose name may be no text.
    pub(crate) fn put(&mut self, path: VPath, kind: EntryKind, size: u64) {
        let id = FileId(self.items.len() as u128 + 1);
        let mut entry = Entry::new(path.file_name().expect("a name"), kind);
        entry.size = size;
        entry.volume_id = Some(VolumeId(1));
        entry.file_id = Some(id);
        self.items.entry(path).or_insert(entry);
    }

    pub(crate) fn item(&mut self, way: &str) -> &mut Entry {
        self.items.get_mut(&at(way)).expect("an item")
    }

    pub(crate) fn gate(&self, way: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        let mut gates = self.gates.lock().expect("the gates");
        gates.insert(at(way), Arc::clone(&gate));
        gate
    }

    /// The folders listed since this was asked last.
    pub(crate) fn listed(&self) -> Vec<VPath> {
        std::mem::take(&mut self.listed.lock().expect("the lists"))
    }

    /// The volume `id` is mounted at `top` now, in the place of what was there.
    pub(crate) fn put_in(&self, top: &VPath, id: &str) {
        let mount = Mount::new(top.as_local().expect("a local path"), id);
        let mut mounts = self.mounts.lock().expect("the mounts");
        mounts.insert(top.clone(), mount);
    }

    fn take_out(&self, top: &VPath) {
        self.mounts.lock().expect("the mounts").remove(top);
    }

    /// The folders whose volume was asked for since this was asked last.
    pub(crate) fn sought(&self) -> Vec<VPath> {
        std::mem::take(&mut self.sought.lock().expect("the mounts"))
    }
}

fn no(op: &str) -> Error {
    Error::Unsupported(format!("{op} is not used here"))
}

fn fails(path: &VPath, kind: io::ErrorKind) -> Error {
    Error::io("read", path.clone(), io::Error::from(kind))
}

impl Provider for Memory {
    fn scheme(&self) -> Scheme {
        Scheme::Local
    }

    fn capabilities(&self, _: &VPath) -> Capabilities {
        Capabilities::empty()
    }

    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        cancel.check()?;
        self.listed.lock().expect("the lists").push(dir.clone());
        {
            let mut reading = self.reading.lock().expect("the lists");
            reading.0 += 1;
            reading.1 = reading.1.max(reading.0);
        }
        let gate = self.gates.lock().expect("the gates").get(dir).cloned();
        if let Some(gate) = gate {
            gate.pass();
        }
        self.reading.lock().expect("the lists").0 -= 1;
        if dir.file_name() == Some(OsStr::new("locked")) {
            return Err(fails(dir, io::ErrorKind::PermissionDenied));
        }
        let inside = |(path, _): &(&VPath, &Entry)| path.parent().as_ref() == Some(dir);
        let entries: Vec<Entry> = self
            .items
            .iter()
            .filter(inside)
            .map(|(_, entry)| entry.clone())
            .collect();
        for batch in entries.chunks(2) {
            cancel.check()?;
            sink(batch.to_vec());
        }
        Ok(())
    }

    fn stat(&self, path: &VPath) -> Result<Entry> {
        let found = self.items.get(path).cloned();
        found.ok_or_else(|| fails(path, io::ErrorKind::NotFound))
    }

    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        let mut entry = self.stat(path)?;
        if entry.kind == EntryKind::Symlink {
            entry.kind = EntryKind::Dir;
        }
        Ok(entry)
    }

    fn create_dir(&self, _: &VPath) -> Result<()> {
        Err(no("create_dir"))
    }

    fn create_file(&self, _: &VPath) -> Result<()> {
        Err(no("create_file"))
    }

    fn rename(&self, _: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
        Err(no("rename"))
    }

    fn delete(&self, _: &VPath, _: DeleteMode) -> Result<Deleted> {
        Err(no("delete"))
    }

    fn open_read(&self, _: &VPath) -> Result<Box<dyn ReadStream>> {
        Err(no("open_read"))
    }

    fn open_write(&self, _: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
        Err(no("open_write"))
    }

    fn space(&self, _: &VPath) -> Result<Option<DiskSpace>> {
        Ok(self.space)
    }

    fn resolved(&self, path: &VPath) -> Option<VPath> {
        let (_, real) = self.leads.as_ref().filter(|(link, _)| link == path)?;
        Some(real.clone())
    }

    fn watch(&self, _: &VPath, _: WatchSink) -> Result<WatchHandle> {
        Err(no("watch"))
    }

    fn mount(&self, path: &VPath) -> Option<Mount> {
        self.sought.lock().expect("the mounts").push(path.clone());
        let mounts = self.mounts.lock().expect("the mounts");
        let mut holders = std::iter::successors(Some(path.clone()), VPath::parent);
        holders.find_map(|holder| mounts.get(&holder).cloned())
    }
}

pub(crate) fn vfs_of(memory: Memory) -> (Vfs, Arc<Memory>) {
    let memory = Arc::new(memory);
    let mut vfs = Vfs::new();
    vfs.register(Arc::clone(&memory) as Arc<dyn Provider>);
    (vfs, memory)
}

pub(crate) fn sum(bytes: u64, files: u64, folders: u64) -> Sum {
    Sum {
        bytes,
        files,
        folders,
        unreadable: 0,
        whole: true,
    }
}

/// Every folder is entered, and there is no limit.
const ALL: How<'static> = How {
    until: None,
    online: false,
    link: false,
    look: &|_| Look::Enter,
};

/// What counting `way` gives, and the folders it told of with their sums, in order.
fn counted(vfs: &Vfs, way: &str, how: &How<'_>) -> (Option<Sum>, Vec<(VPath, Sum)>) {
    let mut done = Vec::new();
    let sum = count(vfs, &at(way), how, &CancelToken::new(), &mut |step| {
        if let Step::Done { folder, sum } = step {
            done.push((folder.clone(), sum));
        }
    });
    (sum, done)
}

/// A desk that counts what `vfs` lists, on the disks [`Made`] up here.
pub(crate) fn desk_of(vfs: &Vfs) -> Desk {
    Desk::with(vfs.clone(), Arc::new(Made::default()), PACE)
}

#[test]
fn every_folder_below_has_its_sum() {
    let (vfs, _) = vfs_of(Memory::of(&[
        ("top/a.txt", 3),
        ("top/sub/b", 10),
        ("top/sub/deep/c", 5),
        ("top/empty/", 0),
    ]));
    let mut files = Vec::new();
    let mut done = Vec::new();
    let whole = count(
        &vfs,
        &at("top"),
        &ALL,
        &CancelToken::new(),
        &mut |step| match step {
            Step::File { folder, entry } => files.push(folder.join(&entry.name).expect("a name")),
            Step::Done { folder, sum } => done.push((folder.clone(), sum)),
            Step::LeftOut { .. } => panic!("nothing is left out"),
        },
    );
    assert_eq!(whole, Some(sum(18, 3, 3)));
    files.sort();
    assert_eq!(
        files,
        [at("top/a.txt"), at("top/sub/b"), at("top/sub/deep/c")]
    );
    assert_eq!(done.last(), Some(&(at("top"), sum(18, 3, 3))));
    let place = |way: &str| done.iter().position(|(folder, _)| *folder == at(way));
    assert!(place("top/sub/deep") < place("top/sub"), "{done:?}");
    done.sort_by(|one, other| one.0.cmp(&other.0));
    assert_eq!(
        done,
        [
            (at("top"), sum(18, 3, 3)),
            (at("top/empty"), sum(0, 0, 0)),
            (at("top/sub"), sum(15, 2, 1)),
            (at("top/sub/deep"), sum(5, 1, 0)),
        ]
    );
}

#[test]
fn properties_count_as_before() {
    let mut memory = Memory::of(&[
        ("top/a.txt", 3),
        ("top/locked/x", 1),
        ("top/sub/b", 10),
        ("top/sub/deep/c", 5),
        ("top/mnt/big", 1000),
    ]);
    memory.item("top/mnt").volume_id = Some(VolumeId(2));
    let entry = memory.item("top").clone();
    let (vfs, _) = vfs_of(memory);
    let request = MeasureRequest {
        generation: 1,
        items: vec![MeasureItem {
            path: at("top"),
            entry: Some(entry),
        }],
        single: false,
        online: false,
    };
    let tally = measure(&request, &vfs, &CancelToken::new(), LONG, &mut |_| {});
    let tally = tally.expect("not stopped");
    let (whole, _) = counted(&vfs, "top", &ALL);
    let whole = whole.expect("not stopped");
    assert_eq!((tally.files, tally.folders, tally.bytes), (3, 3, 18));
    assert_eq!((tally.unreadable, tally.elsewhere), (1, 1));
    assert_eq!(
        (whole.files, whole.folders, whole.bytes, whole.unreadable),
        (tally.files, tally.folders, tally.bytes, tally.unreadable)
    );
    assert!(!whole.whole);
}

#[test]
fn a_link_is_not_followed_and_another_volume_not_entered() {
    let mut memory = Memory::of(&[
        ("top/sub/b", 10),
        ("top/mnt/big", 1000),
        ("top/sub/back/", 0),
    ]);
    memory.add("top/link", EntryKind::Symlink, 40);
    // The top itself once more, mounted below it.
    let top = memory.item("top").file_id;
    memory.item("top/sub/back").file_id = top;
    let (vfs, memory) = vfs_of(memory);
    // The link is an item, without a size of its own.
    assert_eq!(counted(&vfs, "top/sub", &ALL).0, Some(sum(10, 1, 1)));
    memory.listed();
    let (all, _) = counted(&vfs, "top", &ALL);
    assert_eq!(all, Some(sum(1010, 3, 2)));
    assert_eq!(memory.listed().len(), 3);

    let mut memory = Memory::of(&[("top/sub/b", 10), ("top/mnt/big", 1000)]);
    memory.item("top/mnt").volume_id = Some(VolumeId(2));
    let (vfs, memory) = vfs_of(memory);
    let (all, done) = counted(&vfs, "top", &ALL);
    let unfinished = Sum {
        whole: false,
        ..sum(10, 1, 1)
    };
    assert_eq!(all, Some(unfinished));
    assert!(!memory.listed().contains(&at("top/mnt")));
    // It is not known to be empty.
    assert!(!done.iter().any(|(folder, _)| *folder == at("top/mnt")));
}

#[test]
fn the_link_that_is_asked_for_is_followed_when_that_is_wanted() {
    let mut memory = Memory::of(&[
        ("top/mnt/a", 5),
        ("top/mnt/sub/b", 7),
        ("top/mnt/sub/link/c", 9),
    ]);
    memory.item("top/mnt").kind = EntryKind::Symlink;
    memory.item("top/mnt/sub/link").kind = EntryKind::Symlink;
    let (vfs, memory) = vfs_of(memory);
    let unread = Sum {
        unreadable: 1,
        whole: false,
        ..Sum::NONE
    };
    assert_eq!(counted(&vfs, "top/mnt", &ALL).0, Some(unread));
    assert_eq!(memory.listed(), []);
    let how = How { link: true, ..ALL };
    let (all, done) = counted(&vfs, "top/mnt", &how);
    // The one in it is an item as any.
    assert_eq!(all, Some(sum(12, 3, 1)));
    assert_eq!(done[0].0, at("top/mnt/sub"));
    assert_eq!(memory.listed(), ["top/mnt", "top/mnt/sub"].map(at));
    // A folder that is no link is what it was.
    assert_eq!(counted(&vfs, "top/mnt/sub", &how).0, Some(sum(7, 2, 0)));
}

#[test]
fn an_online_folder_is_not_entered_and_the_sum_says_so() {
    let mut memory = Memory::of(&[("top/cloud/a", 5), ("top/b", 7)]);
    memory.item("top/cloud").attributes |= Attributes::OFFLINE;
    // What a file is large is known without its content.
    memory.item("top/b").attributes |= Attributes::OFFLINE;
    let (vfs, memory) = vfs_of(memory);
    let left_out = |bytes, files, folders| Sum {
        unreadable: 1,
        whole: false,
        ..sum(bytes, files, folders)
    };
    let (all, done) = counted(&vfs, "top", &ALL);
    assert_eq!(all, Some(left_out(7, 1, 1)));
    assert_eq!(done[0], (at("top/cloud"), left_out(0, 0, 0)));
    // Nor is it when it is the one that is asked for.
    assert_eq!(counted(&vfs, "top/cloud", &ALL).0, Some(left_out(0, 0, 0)));
    assert_eq!(memory.listed(), [at("top")]);

    let how = How {
        online: true,
        ..ALL
    };
    assert_eq!(counted(&vfs, "top", &how).0, Some(sum(12, 2, 1)));
}

#[test]
fn it_tells_what_it_leaves_out_and_why() {
    let mut memory = Memory::of(&[
        ("top/cloud/a", 5),
        ("top/disk/b", 7),
        ("top/locked/c", 1),
        ("top/sub/d", 2),
        ("top/sub/back/", 0),
    ]);
    memory.item("top/cloud").attributes |= Attributes::OFFLINE;
    memory.item("top/disk").volume_id = Some(VolumeId(2));
    memory.item("top/sub/back").file_id = memory.item("top").file_id;
    let (vfs, _) = vfs_of(memory);
    let told = |way: &str| {
        let mut told = Vec::new();
        count(
            &vfs,
            &at(way),
            &ALL,
            &CancelToken::new(),
            &mut |step| match step {
                Step::LeftOut { folder, why } => told.push((folder.clone(), Some(why))),
                Step::Done { folder, .. } => told.push((folder.clone(), None)),
                Step::File { .. } => {}
            },
        );
        told.retain(|(folder, _)| *folder != at("top"));
        told.sort_by(|one, other| one.0.cmp(&other.0));
        told
    };
    assert_eq!(
        told("top"),
        [
            (at("top/cloud"), Some(Apart::Online)),
            (at("top/cloud"), None),
            (at("top/disk"), Some(Apart::Elsewhere)),
            (at("top/locked"), None),
            (at("top/sub"), None),
            (at("top/sub/back"), Some(Apart::Twice)),
        ]
    );
    // So it does of the one that is asked for.
    assert_eq!(
        told("top/cloud"),
        [
            (at("top/cloud"), Some(Apart::Online)),
            (at("top/cloud"), None)
        ]
    );
    assert_eq!(told("top/locked"), [(at("top/locked"), None)]);
}

#[test]
fn an_unreadable_folder_leaves_it_unfinished() {
    let (vfs, _) = vfs_of(Memory::of(&[("top/locked/a", 5), ("top/b", 7)]));
    let (all, done) = counted(&vfs, "top", &ALL);
    let unfinished = |bytes, files, folders| Sum {
        unreadable: 1,
        whole: false,
        ..sum(bytes, files, folders)
    };
    assert_eq!(all, Some(unfinished(7, 1, 1)));
    assert_eq!(done[0], (at("top/locked"), unfinished(0, 0, 0)));
    // One that is gone is not empty.
    assert_eq!(counted(&vfs, "gone", &ALL).0, Some(unfinished(0, 0, 0)));
}

#[test]
fn the_limit_stops_it_and_what_was_counted_stays() {
    let (vfs, memory) = vfs_of(Memory::of(&[("top/a", 7), ("top/b", 1), ("top/sub/c", 5)]));
    let how = How {
        until: Some(Instant::now()),
        ..ALL
    };
    let (all, done) = counted(&vfs, "top", &how);
    let found = Sum {
        whole: false,
        ..sum(8, 2, 0)
    };
    assert_eq!(all, Some(found));
    assert_eq!(done, [(at("top"), found)]);
    assert_eq!(memory.listed(), [at("top")]);
    // One that is stopped by hand gives nothing.
    let stopped = CancelToken::new();
    stopped.cancel();
    let none = count(&vfs, &at("top"), &ALL, &stopped, &mut |_| panic!("told"));
    assert_eq!(none, None);
}

#[test]
fn a_known_folder_below_is_not_read_again() {
    let (vfs, memory) = vfs_of(Memory::of(&[
        ("top/a", 1),
        ("top/sub/b", 2),
        ("top/out/c", 4),
    ]));
    let look = |folder: &VPath| match folder.file_name().and_then(OsStr::to_str) {
        Some("sub") => Look::Known(sum(1000, 10, 5)),
        Some("out") => Look::LeaveOut,
        _ => Look::Enter,
    };
    let (all, done) = counted(&vfs, "top", &How { look: &look, ..ALL });
    let unfinished = Sum {
        unreadable: 1,
        whole: false,
        ..sum(1001, 11, 7)
    };
    assert_eq!(all, Some(unfinished));
    assert_eq!(done, [(at("top"), unfinished)], "the others are known");
    assert_eq!(memory.listed(), [at("top")]);

    let bench = Bench::new(
        Memory::of(&[("one/top/a", 1), ("one/top/sub/b", 2), ("one/top/new/c", 4)]),
        PACE,
    );
    assert_eq!(bench.count("one/top/sub"), Some(sum(2, 1, 0)));
    bench.memory.listed();
    assert_eq!(bench.count("one/top"), Some(sum(7, 3, 2)));
    assert_eq!(
        bench.memory.listed(),
        [at("one/top"), at("one/top/new")],
        "`sub` is known"
    );
    // What is known is told without a look at the disk.
    assert_eq!(bench.count("one/top"), Some(sum(7, 3, 2)));
    assert_eq!(bench.memory.listed(), []);
    // But it is counted anew for whoever asks for that.
    let (_turn, heard) = bench.ask(&["one/top"], Why::Asked);
    assert!(
        heard
            .to_the_end()
            .contains(&Counted::Done(at("one/top"), sum(7, 3, 2)))
    );
    assert_eq!(bench.memory.listed().len(), 3);
}

/// Without the delay, and with limits that no test comes to.
const PACE: Pace = Pace {
    delay: Duration::ZERO,
    folder: LONG,
    visit: LONG,
    again: Duration::ZERO,
    old: LONG,
    most: 1000,
};

/// The disks of a test. The first name of a path is the volume, and what is before its dot the disk:
/// `one.c` and `one.d` are two volumes of one disk. One that starts with `server` is no disk of this
/// machine, and the system asks about each folder `private`, and about `docs` on `usb`. A folder `link`
/// leads to `usb`, and a folder `round` on one disk to the one on another, which leads back.
#[derive(Debug, Default)]
struct Made {
    /// The folders the system was asked about, in order.
    looked: Mutex<Vec<VPath>>,
    /// The disks that were asked anything.
    met: Mutex<BTreeSet<String>>,
    /// What holds each question for a folder on the disk.
    dead: Mutex<HashMap<String, Arc<Gate>>>,
    /// What holds each look at whether the system asks about a folder.
    slow: Mutex<Option<Arc<Gate>>>,
    /// What holds each question for what keeps some folders.
    unsure: Mutex<Option<Arc<Gate>>>,
}

fn volume_of(folder: &Path) -> Option<String> {
    let top = std::env::temp_dir().join("counted");
    let way = folder.strip_prefix(top).ok()?;
    Some(way.iter().next()?.to_string_lossy().into_owned())
}

/// The top folder of `volume`.
fn top_of(volume: &str) -> PathBuf {
    at(volume).as_local().expect("a local path").to_path_buf()
}

impl Made {
    /// The disk `name` does not say what it is, until the gate is opened.
    fn dies(&self, name: &str) -> Arc<Gate> {
        let gate = Arc::new(Gate::default());
        let mut dead = self.dead.lock().expect("the disks");
        dead.insert(name.to_owned(), Arc::clone(&gate));
        gate
    }

    /// The disk with `path` is asked something.
    fn meet(&self, path: &Path) {
        let Some(volume) = volume_of(path) else {
            return;
        };
        let gate = self.dead.lock().expect("the disks").get(&volume).cloned();
        self.met.lock().expect("the disks").insert(volume);
        if let Some(gate) = gate {
            gate.pass();
        }
    }
}

impl Disks for Made {
    fn keepers(&self, folders: &[VPath]) -> Vec<PathBuf> {
        let gate = self.unsure.lock().expect("the disks").clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let paths = folders.iter().filter_map(VPath::as_local);
        paths
            .map(|path| top_of(&volume_of(path).expect("a disk")))
            .collect()
    }

    fn target(&self, path: &Path) -> Option<PathBuf> {
        self.meet(path);
        match path.file_name()?.to_str()? {
            "link" if volume_of(path).is_some() => Some(top_of("usb")),
            "round" if volume_of(path)? == "one" => Some(top_of("two").join("round")),
            "round" => Some(top_of("one").join("round")),
            _ => None,
        }
    }

    fn look(&self, folder: &VPath) -> Seen {
        self.looked.lock().expect("the disks").push(folder.clone());
        let path = folder.as_local().expect("a local path");
        self.meet(path);
        let volume = volume_of(path).expect("a disk");
        let disk = volume.split('.').next().unwrap_or_default();
        Seen {
            disk: Some(DiskId::new(disk)),
            local: !volume.starts_with("server"),
            keeper: top_of(&volume),
        }
    }

    fn questions(&self, folder: &VPath) -> Vec<VPath> {
        let gate = self.slow.lock().expect("the disks").clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let path = folder.as_local().expect("a local path");
        let docs = top_of("usb").join("docs");
        let asked = path
            .ancestors()
            .filter(|one| volume_of(one).is_some())
            .filter(|one| one.ends_with("private") || **one == docs);
        asked
            .map(|one| VPath::local(one).expect("a local path"))
            .collect()
    }

    fn may_ask(&self) -> bool {
        true
    }
}

struct Bench {
    memory: Arc<Memory>,
    disks: Arc<Made>,
    desk: Desk,
}

/// What a turn is told.
struct Heard(Receiver<Counted>);

impl Heard {
    fn next(&self) -> Counted {
        self.0.recv_timeout(WAIT).expect("something is told")
    }

    /// All up to the end of the turn.
    fn to_the_end(&self) -> Vec<Counted> {
        let mut all = Vec::new();
        loop {
            match self.next() {
                Counted::Ended => return all,
                one => all.push(one),
            }
        }
    }

    /// The folders whose count began, and nothing else, up to the end.
    fn begun(&self) -> Vec<VPath> {
        let all = self.to_the_end().into_iter();
        all.filter_map(|one| match one {
            Counted::Began(folder) => Some(folder),
            _ => None,
        })
        .collect()
    }

    /// Nothing more is told for now.
    #[track_caller]
    fn is_quiet(&self) {
        let told = self.0.recv_timeout(QUIET).ok();
        assert_eq!(told, None);
    }
}

impl Bench {
    fn new(memory: Memory, pace: Pace) -> Bench {
        let (vfs, memory) = vfs_of(memory);
        let disks = Arc::new(Made::default());
        let desk = Desk::with(vfs, Arc::clone(&disks) as Arc<dyn Disks>, pace);
        Bench {
            memory,
            disks,
            desk,
        }
    }

    fn ask(&self, ways: &[&str], why: Why) -> (Turn, Heard) {
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        let folders = ways.iter().map(|way| at(way)).collect();
        let turn = self.desk.ask(folders, why, move |counted| {
            let _ = tell.lock().expect("one teller").send(counted);
        });
        (turn, Heard(told))
    }

    /// What a turn by itself says of the one folder `way`; `None` when it is not counted.
    fn count(&self, way: &str) -> Option<Sum> {
        let (_turn, heard) = self.ask(&[way], Why::Shown);
        let told = heard.to_the_end();
        told.into_iter().find_map(|one| match one {
            Counted::Done(folder, sum) if folder == at(way) => Some(sum),
            _ => None,
        })
    }

    fn is_stale(&self, way: &str) -> Option<bool> {
        self.desk.known(&at(way)).map(|(_, stale)| stale)
    }

    /// Waits until nothing reads on the disk of `way`, which ends what is counted there.
    fn leave(&self, way: &str) {
        let since = Instant::now();
        while !self.desk.leave(&at(way)) {
            assert!(since.elapsed() < WAIT, "something reads there still");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn one_walk_for_each_disk_and_two_in_all() {
    let bench = Bench::new(
        Memory::of(&[
            ("one.c/a/x", 1),
            ("one.d/b/x", 1),
            ("two/c/x", 1),
            ("three/d/x", 1),
        ]),
        PACE,
    );
    let ways = ["one.c/a", "one.d/b", "two/c", "three/d"];
    let [a, b, c, d] = ways.map(|way| bench.memory.gate(way));
    let (_turn, heard) = bench.ask(&ways, Why::Shown);
    // Whichever volume the system has an answer for first.
    let (first, other) = match first_of([&a, &b]) {
        0 => (&a, &b),
        _ => (&b, &a),
    };
    c.wait_for();
    std::thread::sleep(QUIET);
    assert_eq!(other.came(), 0, "the other volume of a disk that is read");
    assert_eq!(d.came(), 0, "a third disk");
    first.open();
    other.wait_for();
    assert_eq!(d.came(), 0, "a third disk");
    for gate in [other, &c, &d] {
        gate.open();
    }
    let done = heard.to_the_end();
    let done = done.iter().filter(|one| matches!(one, Counted::Done(..)));
    assert_eq!(done.count(), 4);
    assert_eq!(bench.memory.reading.lock().expect("the lists").1, 2);
    // Each volume was asked about once.
    assert_eq!(bench.disks.looked.lock().expect("the disks").len(), 4);
}

#[test]
fn the_disk_is_asked_about_once_for_a_list() {
    let bench = Bench::new(
        Memory::of(&[
            ("one/a/x", 1),
            ("one/b/x", 1),
            ("one/c/x", 1),
            ("server/d/x", 1),
        ]),
        PACE,
    );
    let (_turn, heard) = bench.ask(&["one/a", "one/b", "one/c"], Why::Shown);
    assert_eq!(heard.begun(), [at("one/a"), at("one/b"), at("one/c")]);
    assert_eq!(
        *bench.disks.looked.lock().expect("the disks"),
        [at("one/a")]
    );
}

#[test]
fn a_server_is_counted_only_when_asked_or_when_all_is() {
    let bench = Bench::new(Memory::of(&[("server/a/x", 5), ("one/b/x", 1)]), PACE);
    let (_turn, heard) = bench.ask(&["server/a", "one/b"], Why::Shown);
    let told = heard.to_the_end();
    assert!(
        told.contains(&Counted::NotCounted(at("server/a"))),
        "{told:?}"
    );
    assert!(told.contains(&Counted::Done(at("one/b"), sum(1, 1, 0))));
    assert_eq!(bench.memory.listed(), [at("one/b")]);
    let (_turn, heard) = bench.ask(&["server/a"], Why::Asked);
    assert!(
        heard
            .to_the_end()
            .contains(&Counted::Done(at("server/a"), sum(5, 1, 0)))
    );
    bench.desk.touched(&[at("server/a")]);
    bench.desk.set_everywhere(true);
    assert_eq!(bench.count("server/a"), Some(sum(5, 1, 0)));
    assert_eq!(bench.memory.listed().len(), 2);
}

#[test]
fn a_job_makes_it_rest() {
    let bench = Bench::new(
        Memory::of(&[("one/a/sub/x", 5), ("one/b/x", 1), ("one/c/x", 2)]),
        PACE,
    );
    let gate = bench.memory.gate("one/a/sub");
    let (_shown, shown) = bench.ask(&["one/a", "one/b"], Why::Shown);
    gate.wait_for();
    bench.desk.rest(true);
    gate.open();
    // What the user asked for goes on, on the same disk.
    let (_asked, asked) = bench.ask(&["one/c"], Why::Asked);
    assert!(
        asked
            .to_the_end()
            .contains(&Counted::Done(at("one/c"), sum(2, 1, 0)))
    );
    assert_eq!(shown.next(), Counted::Began(at("one/a")));
    shown.is_quiet();
    bench.desk.rest(false);
    let told = shown.to_the_end();
    assert_eq!(
        told,
        [
            Counted::Began(at("one/a")),
            Counted::Done(at("one/a"), sum(5, 1, 1)),
            Counted::Began(at("one/b")),
            Counted::Done(at("one/b"), sum(1, 1, 0)),
        ]
    );
}

#[test]
fn what_the_user_asks_for_goes_before_what_shows() {
    let bench = Bench::new(
        Memory::of(&[
            ("one/a/x", 5),
            ("one/b/x", 1),
            ("one/c/x", 2),
            ("two/d/x", 1),
        ]),
        PACE,
    );
    let gate = bench.memory.gate("one/a");
    let (_shown, shown) = bench.ask(&["one/a", "one/b"], Why::Shown);
    gate.wait_for();
    let (_asked, asked) = bench.ask(&["one/c", "two/d"], Why::Asked);
    // With this it is known where all of it is, and what is in the way was told to stop.
    assert_eq!(asked.next(), Counted::Began(at("two/d")));
    gate.open();
    assert!(
        asked
            .to_the_end()
            .contains(&Counted::Done(at("one/c"), sum(2, 1, 0)))
    );
    let begun = shown.begun();
    assert_eq!(begun.last(), Some(&at("one/b")));
    // What was put off is counted from the start again.
    let mut listed = bench.memory.listed();
    listed.retain(|folder| *folder != at("two/d"));
    assert_eq!(listed, ["one/a", "one/c", "one/a", "one/b"].map(at));
    assert_eq!(bench.desk.known(&at("one/a")), Some((sum(5, 1, 0), false)));
}

#[test]
fn what_a_job_touched_is_stale_up_to_the_top() {
    let files = [
        ("one/top/sub/deep/x", 1),
        ("one/top/sub/y", 2),
        ("one/top/other/z", 4),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    assert_eq!(bench.count("one/top"), Some(sum(7, 3, 3)));
    let stale = |ways: &[&str]| -> Vec<Option<bool>> {
        ways.iter().map(|way| bench.is_stale(way)).collect()
    };
    let all = [
        "one/top",
        "one/top/sub",
        "one/top/sub/deep",
        "one/top/other",
    ];
    assert_eq!(stale(&all), [Some(false); 4]);
    bench.desk.touched(&[at("one/top/sub")]);
    assert_eq!(
        stale(&all),
        [Some(true), Some(true), Some(false), Some(false)]
    );
    // Only what is stale is read again.
    bench.memory.listed();
    assert_eq!(bench.count("one/top"), Some(sum(7, 3, 3)));
    assert_eq!(bench.memory.listed(), [at("one/top"), at("one/top/sub")]);
    assert_eq!(stale(&all), [Some(false); 4]);
    // A place that may hold another thing by now.
    bench.desk.changed(&[at("one/top/sub")]);
    assert_eq!(
        stale(&all),
        [Some(true), Some(true), Some(true), Some(false)]
    );

    // What changes while it is counted is not known for sure.
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = bench.memory.gate("one/top");
    let (_turn, heard) = bench.ask(&["one/top"], Why::Shown);
    gate.wait_for();
    bench.desk.touched(&[at("one/top/sub/deep")]);
    gate.open();
    heard.to_the_end();
    let stale = all.map(|way| bench.is_stale(way));
    assert_eq!(stale, [Some(true), Some(true), Some(true), Some(false)]);
}

#[test]
fn the_oldest_go_first_beyond_the_most() {
    let files = [
        ("one/top/a/x", 1),
        ("one/top/b/x", 2),
        ("one/top/c/x", 4),
        ("one/last/x", 8),
    ];
    let bench = Bench::new(Memory::of(&files), Pace { most: 3, ..PACE });
    assert_eq!(bench.count("one/top"), Some(sum(7, 3, 3)));
    let known = || {
        ["one/top/a", "one/top/b", "one/top/c", "one/top", "one/last"]
            .into_iter()
            .filter(|way| bench.desk.known(&at(way)).is_some())
            .collect::<Vec<_>>()
    };
    // The top is done last, and stays.
    let first = known();
    assert_eq!(first.len(), 3);
    assert!(first.contains(&"one/top"), "{first:?}");
    assert_eq!(bench.count("one/last"), Some(sum(8, 1, 0)));
    let then = known();
    assert_eq!(then.len(), 3);
    assert!(then.contains(&"one/top") && then.contains(&"one/last"));
}

#[test]
fn what_is_kept_goes_four_levels_down() {
    let bench = Bench::new(Memory::of(&[("one/top/1/2/3/4/5/x", 1)]), PACE);
    assert_eq!(bench.count("one/top"), Some(sum(1, 1, 5)));
    assert_eq!(bench.is_stale("one/top/1/2/3/4"), Some(false));
    assert_eq!(bench.is_stale("one/top/1/2/3/4/5"), None);
}

#[test]
fn what_is_old_is_counted_again() {
    let pace = Pace {
        old: Duration::ZERO,
        ..PACE
    };
    let bench = Bench::new(Memory::of(&[("one/top/x", 1)]), pace);
    assert_eq!(bench.count("one/top"), Some(sum(1, 1, 0)));
    assert_eq!(bench.is_stale("one/top"), Some(true));
    assert_eq!(bench.count("one/top"), Some(sum(1, 1, 0)));
    assert_eq!(bench.memory.listed().len(), 2);
}

#[test]
fn a_dropped_turn_reads_nothing_more() {
    for why in [Why::Shown, Why::Asked] {
        let files = [("one/a/sub/x", 5), ("one/b/x", 1), ("one/c/x", 1)];
        let bench = Bench::new(Memory::of(&files), PACE);
        let gate = bench.memory.gate("one/a");
        let (turn, heard) = bench.ask(&["one/a", "one/b"], why);
        gate.wait_for();
        drop(turn);
        gate.open();
        // This waits for the disk, and puts off nobody.
        assert_eq!(bench.count("one/c"), Some(sum(1, 1, 0)));
        assert_eq!(bench.memory.listed(), [at("one/a"), at("one/c")]);
        assert_eq!(heard.next(), Counted::Began(at("one/a")));
        heard.is_quiet();
        assert_eq!(bench.desk.known(&at("one/a")), None);
    }
}

#[test]
fn who_has_dropped_a_turn_is_told_nothing_more() {
    let bench = Bench::new(Memory::of(&[("one/a/x", 1)]), PACE);
    let gate = Arc::new(Gate::default());
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let held = Arc::clone(&gate);
    // They are on no disk, and so told all at once.
    let folders = ["one/b.zip", "one/c.zip"].map(|way| VPath::archive(&at(way)));
    let turn = bench.desk.ask(folders.to_vec(), Why::Asked, move |one| {
        let _ = tell.lock().expect("one teller").send(one);
        held.pass();
    });
    gate.wait_for();
    drop(turn);
    gate.open();
    // The teller goes with the turn, and its end of the channel with it.
    let all: Vec<Counted> = std::iter::from_fn(|| told.recv_timeout(WAIT).ok()).collect();
    assert_eq!(all, [Counted::NotCounted(folders[0].clone())]);
}

#[test]
fn what_shows_is_counted_after_a_while_and_what_is_asked_for_at_once() {
    let pace = Pace {
        delay: LONG,
        ..PACE
    };
    let bench = Bench::new(Memory::of(&[("one/a/x", 1), ("one/b/x", 2)]), pace);
    let (_shown, shown) = bench.ask(&["one/a"], Why::Shown);
    let (_asked, asked) = bench.ask(&["one/b"], Why::Asked);
    let done = Counted::Done(at("one/b"), sum(2, 1, 0));
    assert!(asked.to_the_end().contains(&done));
    shown.is_quiet();
    assert_eq!(bench.memory.listed(), [at("one/b")]);
}

#[test]
fn a_disk_that_does_not_answer_holds_one_thread() {
    let bench = Bench::new(
        Memory::of(&[
            ("dead/a/x", 5),
            ("dead/b/x", 5),
            ("one/c/x", 1),
            ("two/d/x", 1),
        ]),
        PACE,
    );
    let gate = bench.disks.dies("dead");
    for why in [Why::Shown, Why::Asked, Why::Shown, Why::Asked] {
        let (_turn, _heard) = bench.ask(&["dead/a", "dead/b"], why);
        gate.wait_for();
        // The others are counted all the while, two at a time.
        assert_eq!(bench.count("one/c"), Some(sum(1, 1, 0)));
        bench.desk.touched(&[at("one/c")]);
    }
    assert_eq!(gate.came(), 1);
    let gates = ["one/c", "two/d"].map(|way| bench.memory.gate(way));
    let (_turn, _heard) = bench.ask(&["dead/a", "one/c", "two/d"], Why::Shown);
    for gate in &gates {
        gate.wait_for();
    }
    for gate in &gates {
        gate.open();
    }
    assert_eq!(gate.came(), 1);
    gate.open();

    // It stops in the middle of a list.
    let bench = Bench::new(Memory::of(&[("dead/a/x", 5), ("dead/b/x", 5)]), PACE);
    let gates = ["dead/a", "dead/b"].map(|way| bench.memory.gate(way));
    for _ in 0..4 {
        let (_turn, _heard) = bench.ask(&["dead/a", "dead/b"], Why::Shown);
        gates[0].wait_for();
    }
    std::thread::sleep(QUIET);
    assert_eq!(gates.each_ref().map(|gate| gate.came()), [1, 0]);
    for gate in &gates {
        gate.open();
    }
}

#[test]
fn a_dead_disk_behind_a_link_keeps_only_itself_from_being_counted() {
    let files = [("one/link/a/x", 5), ("one/c/x", 1), ("usb/b/x", 1)];
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = bench.disks.dies("usb");
    for why in [Why::Shown, Why::Asked] {
        let (turn, _heard) = bench.ask(&["one/link/a"], why);
        gate.wait_for();
        // The disk that the link is on goes on, while somebody waits for the other and after that.
        for turn in [Some(turn), None] {
            assert_eq!(bench.count("one/c"), Some(sum(1, 1, 0)));
            bench.desk.touched(&[at("one/c")]);
            drop(turn);
        }
    }
    // By its own name it gets no second thread either.
    let (_turn, _heard) = bench.ask(&["usb/b"], Why::Asked);
    std::thread::sleep(QUIET);
    assert_eq!(gate.came(), 1);
    gate.open();
}

#[test]
fn what_a_link_leads_to_is_not_in_it() {
    let mut memory = Memory::of(&[("one/c/x", 1), ("one/round/a/x", 1)]);
    memory.add("one/link", EntryKind::Symlink, 0);
    let bench = Bench::new(memory, PACE);
    let gate = bench.disks.dies("usb");
    let (_turn, heard) = bench.ask(&["one/link", "one/round/a", "one/c"], Why::Asked);
    let told = heard.to_the_end();
    let unread = Sum {
        unreadable: 1,
        whole: false,
        ..Sum::NONE
    };
    assert!(
        told.contains(&Counted::Done(at("one/link"), unread)),
        "{told:?}"
    );
    assert_eq!(gate.came(), 0);
    // Links that lead round and round are given up.
    assert!(told.contains(&Counted::NotCounted(at("one/round/a"))));
    assert!(told.contains(&Counted::Done(at("one/c"), sum(1, 1, 0))));
}

#[test]
fn an_eject_waits_for_no_count() {
    let bench = Bench::new(
        Memory::of(&[("usb/a/sub/x", 5), ("usb/b/x", 1), ("one/c/x", 1)]),
        PACE,
    );
    let gate = bench.memory.gate("usb/a");
    let (_turn, heard) = bench.ask(&["usb/a", "usb/b", "one/c"], Why::Asked);
    gate.wait_for();
    // It comes back at once, although the disk does not.
    assert!(!bench.desk.leave(&at("usb")));
    assert!(!bench.desk.leave(&at("usb")));
    assert!(bench.desk.leave(&at("two")));
    gate.open();
    bench.leave("usb");
    let told = heard.to_the_end();
    for way in ["usb/a", "usb/b"] {
        assert!(told.contains(&Counted::NotCounted(at(way))), "{told:?}");
    }
    assert!(told.contains(&Counted::Done(at("one/c"), sum(1, 1, 0))));
    assert!(!bench.memory.listed().contains(&at("usb/b")));
}

#[test]
fn what_leads_to_a_disk_that_goes_is_left_too() {
    let files = [("one/link/a/x", 5), ("one/link/b/x", 1), ("one/c/x", 1)];
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = bench.memory.gate("one/link/a");
    let (_turn, heard) = bench.ask(&["one/link/a", "one/link/b", "one/c"], Why::Asked);
    gate.wait_for();
    assert!(!bench.desk.leave(&at("usb")));
    gate.open();
    let told = heard.to_the_end();
    for way in ["one/link/a", "one/link/b"] {
        assert!(told.contains(&Counted::NotCounted(at(way))), "{told:?}");
    }
    assert!(told.contains(&Counted::Done(at("one/c"), sum(1, 1, 0))));
    assert!(!bench.memory.listed().contains(&at("one/link/b")));
}

#[test]
fn what_leads_to_a_disk_that_went_is_not_looked_for_there() {
    let files = [("one/link/a/x", 5), ("one/c/x", 1), ("one/d/x", 2)];
    for is_sorted in [false, true] {
        let bench = Bench::new(Memory::of(&files), PACE);
        assert_eq!(bench.count("one/d"), Some(sum(2, 1, 0)));
        // A job works elsewhere: nobody has asked yet where the link leads.
        bench.desk.rest(true);
        let (_turn, heard) = bench.ask(&["one/link/a", "one/c", "one/d"], Why::Shown);
        if is_sorted {
            assert_eq!(heard.next(), Counted::Done(at("one/d"), sum(2, 1, 0)));
        }
        assert!(bench.desk.leave(&at("usb")));
        bench.desk.rest(false);
        let told = heard.to_the_end();
        assert!(
            told.contains(&Counted::NotCounted(at("one/link/a"))),
            "{told:?}"
        );
        assert!(told.contains(&Counted::Done(at("one/c"), sum(1, 1, 0))));
        assert!(!bench.memory.listed().contains(&at("one/link/a")));
        // That disk was asked nothing at all.
        let met = bench.disks.met.lock().expect("the disks").clone();
        assert!(met.contains("one") && !met.contains("usb"), "{met:?}");
    }
}

#[test]
fn what_was_on_a_disk_that_goes_is_forgotten() {
    let files = [
        ("usb/a/sub/x", 5),
        ("usb/b/c/x", 1),
        ("usb/b/d/x", 1),
        ("one/c/x", 1),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    assert_eq!(bench.count("usb/a"), Some(sum(5, 1, 1)));
    assert_eq!(bench.count("one/c"), Some(sum(1, 1, 0)));
    // One of the two below is done, and the other is not, when the disk goes.
    let gates = ["usb/b/c", "usb/b/d"].map(|way| bench.memory.gate(way));
    let (_turn, heard) = bench.ask(&["usb/b"], Why::Shown);
    let (first, other) = match first_of([&gates[0], &gates[1]]) {
        0 => (0, 1),
        _ => (1, 0),
    };
    gates[first].open();
    gates[other].wait_for();
    bench.desk.leave(&at("usb"));
    gates[other].open();
    bench.leave("usb");
    assert_eq!(
        heard.to_the_end(),
        [
            Counted::Began(at("usb/b")),
            Counted::NotCounted(at("usb/b"))
        ]
    );
    // Another disk may be there the next time.
    for way in ["usb/a", "usb/a/sub", "usb/b", "usb/b/c", "usb/b/d"] {
        assert_eq!(bench.desk.known(&at(way)), None, "{way}");
    }
    assert!(bench.desk.known(&at("one/c")).is_some());
    // That takes no room for long either.
    let since = Instant::now();
    while bench.desk.kept() > 1 {
        assert!(since.elapsed() < WAIT, "nobody takes it out");
        std::thread::sleep(Duration::from_millis(1));
    }

    // Nor is anybody kept waiting for what rests.
    bench.desk.rest(true);
    let (_turn, heard) = bench.ask(&["usb/a"], Why::Shown);
    assert!(bench.desk.leave(&at("usb")));
    assert_eq!(heard.to_the_end(), [Counted::NotCounted(at("usb/a"))]);
}

/// The roots that `desk` tells of, in order.
fn swaps_of(desk: &Desk) -> Receiver<VPath> {
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    desk.when_swapped(move |root| {
        let _ = tell.lock().expect("one teller").send(root);
    });
    told
}

/// Windows gives the next stick the letter of the one before, and nobody may have seen that either went.
#[test]
fn what_was_counted_on_the_disk_before_is_not_known_of_the_next() {
    let files = [
        ("usb/a/sub/x", 5),
        ("usb/b/x", 1),
        ("usb/d/x", 1),
        ("one/c/x", 1),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let swaps = swaps_of(&bench.desk);
    let (usb, one) = (at("usb"), at("one"));
    bench.memory.put_in(&usb, "red");
    bench.memory.put_in(&one, "system");
    // No system is asked for what nobody knows.
    bench.desk.listed(&usb);
    assert_eq!(bench.memory.sought(), []);

    assert_eq!(bench.count("usb/a"), Some(sum(5, 1, 1)));
    assert_eq!(bench.count("one/c"), Some(sum(1, 1, 0)));
    bench.desk.listed(&usb);
    bench.desk.listed(&at("one/c"));
    for way in ["usb/a", "usb/a/sub", "one/c"] {
        assert_eq!(bench.is_stale(way), Some(false), "{way}");
    }

    bench.memory.put_in(&usb, "blue");
    bench.desk.listed(&at("usb/a"));
    for way in ["usb/a", "usb/a/sub"] {
        assert_eq!(bench.desk.known(&at(way)), None, "{way}");
    }
    assert_eq!(bench.is_stale("one/c"), Some(false), "another disk");
    assert_eq!(
        swaps.try_iter().collect::<Vec<_>>(),
        std::slice::from_ref(&usb)
    );

    // One that is there when something is counted is found by that.
    assert_eq!(bench.count("usb/a"), Some(sum(5, 1, 1)));
    bench.memory.put_in(&usb, "red");
    assert_eq!(bench.count("usb/b"), Some(sum(1, 1, 0)));
    assert_eq!(bench.desk.known(&at("usb/a")), None);
    assert_eq!(bench.is_stale("usb/b"), Some(false), "it is of this one");
    assert_eq!(
        swaps.try_iter().collect::<Vec<_>>(),
        std::slice::from_ref(&usb)
    );
    assert_eq!(bench.count("usb/d"), Some(sum(1, 1, 0)));
    assert_eq!(bench.is_stale("usb/b"), Some(false));
    assert_eq!(swaps.try_iter().count(), 0);

    // What took its leave is not waited for.
    bench.leave("usb");
    bench.memory.put_in(&usb, "blue");
    assert_eq!(bench.count("usb/a"), Some(sum(5, 1, 1)));
    assert_eq!(swaps.try_iter().count(), 0);
}

/// Elsewhere a disk is mounted on a folder, which shows in the list of the folder around it and stays there
/// when the disk goes.
#[test]
fn a_disk_that_is_mounted_on_a_folder_is_told_from_what_is_around_it() {
    let files = [("one/top/usb/a/x", 5), ("one/top/b/x", 1)];
    let bench = Bench::new(Memory::of(&files), PACE);
    let swaps = swaps_of(&bench.desk);
    let (one, usb) = (at("one"), at("one/top/usb"));
    let count_both = || {
        assert_eq!(bench.count("one/top/usb"), Some(sum(5, 1, 1)));
        assert_eq!(bench.count("one/top/b"), Some(sum(1, 1, 0)));
    };
    bench.memory.put_in(&one, "system");
    bench.memory.put_in(&usb, "red");
    count_both();
    bench.memory.sought();
    bench.desk.listed_mounts(&one);
    assert_eq!(bench.memory.sought(), [], "it is further down");
    bench.desk.listed_mounts(&at("one/top"));
    assert_eq!(bench.memory.sought(), std::slice::from_ref(&usb));
    assert_eq!(swaps.try_iter().count(), 0);

    bench.memory.put_in(&usb, "blue");
    bench.desk.listed_mounts(&at("one/top"));
    assert_eq!(
        swaps.try_iter().collect::<Vec<_>>(),
        std::slice::from_ref(&usb)
    );
    assert_eq!(bench.desk.known(&usb), None);
    assert_eq!(bench.is_stale("one/top/b"), Some(false));

    // It goes, and the folder is of the disk around it.
    count_both();
    bench.memory.take_out(&usb);
    bench.desk.listed(&usb);
    assert_eq!(
        swaps.try_iter().collect::<Vec<_>>(),
        std::slice::from_ref(&usb)
    );
    assert_eq!(bench.desk.known(&at("one/top/usb/a")), None);
    assert_eq!(bench.is_stale("one/top/b"), Some(false));

    // And comes back on that.
    count_both();
    bench.memory.put_in(&usb, "blue");
    bench.desk.listed(&usb);
    assert_eq!(
        swaps.try_iter().collect::<Vec<_>>(),
        std::slice::from_ref(&usb)
    );
    assert_eq!(bench.desk.known(&usb), None);
    assert_eq!(bench.is_stale("one/top/b"), Some(false));
}

#[test]
fn two_silent_disks_keep_no_third_from_being_counted() {
    let files = [("dead/a/x", 5), ("gone/b/x", 5), ("one/c/x", 1)];
    let pace = Pace {
        folder: Duration::from_millis(20),
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    // One stops in the middle of a list, and the other does not even say what it is.
    let gates = [bench.memory.gate("dead/a"), bench.disks.dies("gone")];
    let (_turn, heard) = bench.ask(&["dead/a", "gone/b", "one/c"], Why::Asked);
    let done = Counted::Done(at("one/c"), sum(1, 1, 0));
    while heard.next() != done {}
    for gate in &gates {
        gate.open();
    }
    let told = heard.to_the_end().into_iter();
    let done = told.filter(|one| matches!(one, Counted::Done(..)));
    assert_eq!(done.count(), 2);
}

#[test]
fn who_panics_when_told_keeps_nobody_else_waiting() {
    let bench = Bench::new(Memory::of(&[("one/a/x", 1), ("one/b/x", 1)]), PACE);
    let _turn = bench.desk.ask(vec![at("one/a")], Why::Shown, |_| {
        panic!("told (this is a part of the test)");
    });
    assert_eq!(bench.count("one/b"), Some(sum(1, 1, 0)));
    assert_eq!(bench.count("one/a"), Some(sum(1, 1, 0)));
}

#[test]
fn a_folder_the_system_asks_about_is_left_out_unless_it_was_opened() {
    let files = [
        ("one/home/a/x", 1),
        ("one/home/private/deep/y", 10),
        ("one/home/private/z", 100),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let unfinished = Sum {
        unreadable: 1,
        whole: false,
        ..sum(1, 1, 2)
    };
    assert_eq!(bench.count("one/home"), Some(unfinished));
    assert_eq!(bench.count("one/home/private"), None, "nor by itself");
    assert_eq!(bench.desk.known(&at("one/home/private")), None);
    let listed = bench.memory.listed();
    assert!(!listed.contains(&at("one/home/private")), "{listed:?}");
    // The user opens a folder in it, which the system asks about: what is there is counted then, and so
    // is what was left out above it.
    bench.desk.opened(&at("one/home/private/deep"));
    assert_eq!(bench.count("one/home/private/deep"), Some(sum(10, 1, 0)));
    assert_eq!(bench.count("one/home"), Some(sum(111, 3, 3)));

    // What shows waits until it is known what the user may see now.
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = Arc::new(Gate::default());
    *bench.disks.slow.lock().expect("the disks") = Some(Arc::clone(&gate));
    bench.desk.opened(&at("one/home/private/deep"));
    gate.wait_for();
    let (_shown, shown) = bench.ask(&["one/home"], Why::Shown);
    let (_asked, asked) = bench.ask(&["two/none"], Why::Asked);
    asked.to_the_end();
    shown.is_quiet();
    assert_eq!(gate.came(), 1);
    gate.open();
    let whole = Counted::Done(at("one/home"), sum(111, 3, 3));
    assert!(shown.to_the_end().contains(&whole));

    // Who asks for it is asked.
    let bench = Bench::new(Memory::of(&files), PACE);
    let (_turn, heard) = bench.ask(&["one/home"], Why::Asked);
    assert!(heard.to_the_end().contains(&whole));
}

#[test]
fn what_is_asked_about_by_itself_is_opened_by_itself() {
    let files = [
        ("one/private/a/x", 1),
        ("one/private/a/private/y", 10),
        ("one/home/private/z", 100),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let unfinished = Sum {
        unreadable: 1,
        whole: false,
        ..sum(1, 1, 1)
    };
    bench.desk.opened(&at("one/private"));
    assert_eq!(bench.count("one/private/a"), Some(unfinished));
    assert_eq!(bench.count("one/home/private"), None);
    // What is known is not told before it is known what is worth more now.
    let gate = Arc::new(Gate::default());
    *bench.disks.unsure.lock().expect("the disks") = Some(Arc::clone(&gate));
    bench.desk.opened(&at("one/private/a/private"));
    gate.wait_for();
    let (_turn, heard) = bench.ask(&["one/private/a"], Why::Shown);
    heard.is_quiet();
    gate.open();
    let whole = Counted::Done(at("one/private/a"), sum(11, 2, 1));
    assert!(heard.to_the_end().contains(&whole));
}

#[test]
fn a_link_hides_nothing_from_what_the_system_asks_about() {
    // The link is in a folder that the system asks about, and what it leads to is not.
    let files = [
        ("one/private/link/home/a/x", 1),
        ("one/private/link/home/private/y", 10),
        ("one/link/docs/z", 100),
        ("usb/docs/z", 100),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let unfinished = Sum {
        unreadable: 1,
        whole: false,
        ..sum(1, 1, 2)
    };
    // Not even the link is read before the folder it is in was opened.
    assert_eq!(bench.count("one/private/link/home"), None);
    bench.desk.opened(&at("one/private"));
    assert_eq!(bench.count("one/private/link/home"), Some(unfinished));
    assert_eq!(bench.count("one/private/link/home/private"), None);
    // Nothing in the name says so here.
    assert_eq!(bench.count("one/link/docs"), None);
    let listed = bench.memory.listed();
    assert_eq!(
        listed,
        ["one/private/link/home", "one/private/link/home/a"].map(at)
    );
    // What was opened by one way is open by the other.
    bench.desk.opened(&at("one/link/docs"));
    assert_eq!(bench.count("one/link/docs"), Some(sum(100, 1, 0)));
    assert_eq!(bench.count("usb/docs"), Some(sum(100, 1, 0)));
}

#[test]
fn what_was_opened_on_a_dead_disk_keeps_nobody_waiting() {
    let files = [("one/c/x", 1), ("one/link/docs/z", 100)];
    let pace = Pace {
        folder: Duration::from_millis(20),
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    let gate = bench.disks.dies("usb");
    for _ in 0..2 {
        bench.desk.opened(&at("one/link/docs"));
        gate.wait_for();
        assert!(bench.count("one/c").is_some());
    }
    assert_eq!(gate.came(), 1);
    gate.open();
    assert_eq!(bench.count("one/link/docs").map(|sum| sum.bytes), Some(100));
}

#[test]
fn a_folder_that_always_changes_is_counted_once_a_minute() {
    let files = [("one/busy/x", 1), ("one/calm/x", 2)];
    let pace = Pace {
        again: LONG,
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    assert_eq!(bench.count("one/busy"), Some(sum(1, 1, 0)));
    bench.desk.touched(&[at("one/busy")]);
    bench.memory.listed();
    let (_turn, heard) = bench.ask(&["one/busy", "one/calm"], Why::Shown);
    assert_eq!(heard.next(), Counted::Began(at("one/calm")));
    assert_eq!(heard.next(), Counted::Done(at("one/calm"), sum(2, 1, 0)));
    // Its time has not come.
    heard.is_quiet();
    assert_eq!(bench.memory.listed(), [at("one/calm")]);
    // By hand it is counted at once.
    let (_asked, asked) = bench.ask(&["one/busy"], Why::Asked);
    assert!(
        asked
            .to_the_end()
            .contains(&Counted::Done(at("one/busy"), sum(1, 1, 0)))
    );

    // Once its time comes it is counted without being asked for again.
    let pace = Pace {
        again: Duration::from_millis(20),
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    for _ in 0..3 {
        assert_eq!(bench.count("one/busy"), Some(sum(1, 1, 0)));
        bench.desk.touched(&[at("one/busy")]);
    }
    assert_eq!(bench.memory.listed().len(), 3);
}

#[test]
fn a_folder_and_a_visit_have_their_time() {
    let files = [("one/a/x", 1), ("one/a/sub/y", 2), ("one/b/x", 4)];
    let pace = Pace {
        folder: Duration::ZERO,
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    let first = Sum {
        whole: false,
        ..sum(1, 1, 1)
    };
    let (_turn, heard) = bench.ask(&["one/a", "one/b"], Why::Shown);
    let told = heard.to_the_end();
    assert!(
        told.contains(&Counted::Done(at("one/a"), first)),
        "{told:?}"
    );
    // That is not what it holds: the next visit goes on with it.
    assert_eq!(bench.desk.known(&at("one/a")), Some((first, true)));
    bench.memory.listed();
    assert_eq!(bench.count("one/a"), Some(first));
    assert_eq!(bench.memory.listed(), [at("one/a")]);
    // By hand there is no end to it.
    let (_turn, heard) = bench.ask(&["one/a"], Why::Asked);
    assert!(
        heard
            .to_the_end()
            .contains(&Counted::Done(at("one/a"), sum(3, 2, 1)))
    );
    assert_eq!(bench.is_stale("one/a"), Some(false));

    let pace = Pace {
        visit: Duration::ZERO,
        ..PACE
    };
    let bench = Bench::new(Memory::of(&files), pace);
    let (_turn, heard) = bench.ask(&["one/a", "one/b"], Why::Shown);
    let none = ["one/a", "one/b"].map(|way| Counted::NotCounted(at(way)));
    assert_eq!(heard.to_the_end(), none);
    assert_eq!(bench.memory.listed(), []);
}

#[test]
fn what_is_on_screen_goes_first() {
    let files = [
        ("one/a/x", 1),
        ("one/b/x", 1),
        ("one/c/x", 1),
        ("one/d/x", 1),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = bench.memory.gate("one/a");
    let (turn, heard) = bench.ask(&["one/a", "one/b", "one/c", "one/d"], Why::Shown);
    gate.wait_for();
    bench.desk.first(&turn, &[at("one/b")]);
    bench
        .desk
        .first(&turn, &[at("one/gone"), at("one/d"), at("one/c")]);
    gate.open();
    assert_eq!(heard.begun(), ["one/a", "one/d", "one/c", "one/b"].map(at));

    // It may be said before anything is known of them.
    bench.desk.changed(&[at("one")]);
    bench.desk.rest(true);
    let (turn, heard) = bench.ask(&["one/a", "one/b", "one/c", "one/d"], Why::Shown);
    bench.desk.first(&turn, &[at("one/c")]);
    bench.desk.rest(false);
    assert_eq!(heard.begun(), ["one/c", "one/a", "one/b", "one/d"].map(at));
}

#[test]
fn nothing_is_counted_by_itself_where_a_disk_is_held() {
    let files = [
        ("one/a/x", 1),
        ("one/a/b/x", 2),
        ("one/c/x", 1),
        ("two/d/x", 1),
    ];
    let bench = Bench::new(Memory::of(&files), PACE);
    let gate = bench.memory.gate("one/a");
    let (_turn, heard) = bench.ask(&["one/a", "two/d"], Why::Shown);
    gate.wait_for();
    let held = bench.desk.hold(&at("one/c"));
    let mut told = Vec::new();
    let both = [
        Counted::Began(at("one/a")),
        Counted::Done(at("two/d"), sum(1, 1, 0)),
    ];
    while !both.iter().all(|one| told.contains(one)) {
        told.push(heard.next());
    }
    gate.open();
    // The disk is held.
    heard.is_quiet();
    // By hand it is counted all the same.
    let (_asked, asked) = bench.ask(&["one/c"], Why::Asked);
    assert!(
        asked
            .to_the_end()
            .contains(&Counted::Done(at("one/c"), sum(1, 1, 0)))
    );
    // What the holder has counted is known, and not when it has changed meanwhile.
    bench.desk.touched(&[at("one/a/b")]);
    held.keep(vec![
        (at("one/e"), sum(9, 1, 0)),
        (at("one/a/b"), sum(2, 1, 0)),
    ]);
    assert_eq!(bench.desk.known(&at("one/e")), Some((sum(9, 1, 0), false)));
    assert_eq!(bench.is_stale("one/a/b"), Some(true));
    drop(held);
    let told = heard.to_the_end();
    assert!(
        told.contains(&Counted::Done(at("one/a"), sum(3, 2, 1))),
        "{told:?}"
    );
}

#[test]
fn a_disk_is_held_through_a_link_too() {
    let files = [("usb/a/x", 1), ("one/c/x", 1)];
    let bench = Bench::new(Memory::of(&files), PACE);
    let held = bench.desk.hold(&at("one/link"));
    let since = Instant::now();
    while !(bench.disks.looked.lock().expect("the disks")).contains(&at("usb")) {
        assert!(since.elapsed() < WAIT, "nobody asked where it leads");
        std::thread::sleep(Duration::from_millis(1));
    }
    let (_turn, heard) = bench.ask(&["usb/a", "one/c"], Why::Shown);
    assert_eq!(heard.next(), Counted::Began(at("one/c")));
    assert_eq!(heard.next(), Counted::Done(at("one/c"), sum(1, 1, 0)));
    heard.is_quiet();
    drop(held);
    assert_eq!(heard.begun(), [at("usb/a")]);
}

#[test]
fn what_is_on_no_disk_is_not_counted() {
    let bench = Bench::new(Memory::of(&[("one/a/x", 1)]), PACE);
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let inside = VPath::archive(&at("one/a.zip"));
    let _turn = bench
        .desk
        .ask(vec![inside.clone()], Why::Asked, move |one| {
            let _ = tell.lock().expect("one teller").send(one);
        });
    let heard = Heard(told);
    assert_eq!(heard.to_the_end(), [Counted::NotCounted(inside)]);
    // No folder is nothing to do.
    let (_turn, heard) = bench.ask(&[], Why::Shown);
    assert_eq!(heard.to_the_end(), []);
}

/// With the disks of the machine it runs on.
#[test]
fn the_folders_of_this_machine_are_counted() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let deep = dir.path().join("top").join("sub");
    std::fs::create_dir_all(&deep).expect("folders");
    std::fs::write(deep.join("a"), [0; 10]).expect("a file");
    std::fs::write(dir.path().join("top").join("b"), [0; 5]).expect("a file");
    let top = VPath::local(dir.path().join("top")).expect("a local path");
    let desk = Desk::new(Vfs::with_local());
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let _turn = desk.ask(vec![top.clone()], Why::Asked, move |one| {
        let _ = tell.lock().expect("one teller").send(one);
    });
    let told = Heard(told).to_the_end();
    assert_eq!(
        told,
        [
            Counted::Began(top.clone()),
            Counted::Done(top.clone(), sum(15, 2, 1)),
        ]
    );
    assert_eq!(desk.known(&top), Some((sum(15, 2, 1), false)));
}

/// A folder `top` of the disk that the folder for temporary files is on, with `many` folders, each with two
/// files of 5 bytes and one more folder with a file of 3.
pub(crate) fn real_folders(many: usize) -> (tempfile::TempDir, VPath) {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let top = dir.path().join("top");
    for number in 0..many {
        let folder = top.join(format!("{number}"));
        std::fs::create_dir_all(folder.join("sub")).expect("folders");
        for (name, bytes) in [("a", 5), ("b", 5)] {
            std::fs::write(folder.join(name), vec![0; bytes]).expect("a file");
        }
        std::fs::write(folder.join("sub").join("c"), [0; 3]).expect("a file");
    }
    let top = VPath::local(top).expect("a local path");
    (dir, top)
}

/// Deletes all folders in `top` but `kept`.
pub(crate) fn delete_all_but(top: &VPath, kept: &VPath) {
    let top = top.as_local().expect("a local path");
    for entry in std::fs::read_dir(top).expect("it is there") {
        let path = entry.expect("an entry").path();
        if kept.as_local() != Some(&path) {
            std::fs::remove_dir_all(path).expect("deleted");
        }
    }
}

/// On a real disk: what goes after the folder above it was read is told to be missing, and the count goes on.
#[test]
fn folders_that_go_while_they_are_counted_leave_it_unfinished() {
    let (_dir, top) = real_folders(20);
    let vfs = Vfs::with_local();
    let mut kept = None;
    let sum_of_all = count(&vfs, &top, &ALL, &CancelToken::new(), &mut |step| {
        if let Step::Done { folder, .. } = step
            && kept.is_none()
            && folder.parent().as_ref() == Some(&top)
        {
            kept = Some(folder.clone());
            delete_all_but(&top, folder);
        }
    });
    let missing = Sum {
        unreadable: 19,
        whole: false,
        ..sum(13, 3, 21)
    };
    assert_eq!(sum_of_all, Some(missing));
    assert!(kept.is_some());

    // And when nothing is left at all, not even the folder itself.
    let (dir, top) = real_folders(3);
    let mut dir = Some(dir);
    let sum_of_all = count(&vfs, &top, &ALL, &CancelToken::new(), &mut |_| {
        if let Some(dir) = dir.take() {
            // On Windows the folder itself may stay as long as it is read: what is in it is gone.
            let _ = dir.close();
        }
    });
    let sum_of_all = sum_of_all.expect("not stopped");
    assert!(
        !sum_of_all.whole && sum_of_all.unreadable > 0,
        "{sum_of_all:?}"
    );
}

/// Somebody deletes them while the desk counts them, whoever is first: each is told of, and the turn ends.
#[test]
fn folders_that_go_while_the_desk_counts_them_keep_nobody_waiting() {
    let (_dir, top) = real_folders(60);
    let folders = (0..60).map(|number| top.join(number.to_string()).expect("a name"));
    let folders: Vec<VPath> = folders.collect();
    let desk = Desk::new(Vfs::with_local());
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let _turn = desk.ask(folders.clone(), Why::Asked, move |one| {
        let _ = tell.lock().expect("one teller").send(one);
    });
    let gone = folders.clone();
    let deletes = std::thread::spawn(move || {
        for folder in gone.iter().rev() {
            // On Windows one that is being read may stay, or what is in it.
            let _ = std::fs::remove_dir_all(folder.as_local().expect("a local path"));
        }
    });
    let told = Heard(told).to_the_end();
    deletes.join().expect("it deletes");
    let mut counted = BTreeSet::new();
    for one in told {
        if let Counted::Done(folder, found) = one {
            assert!(found.files <= 3 && found.bytes <= 13, "{found:?}");
            assert!(counted.insert(folder), "once");
        }
    }
    assert_eq!(counted.len(), folders.len());
}

/// The system has to be followed through links as it goes itself.
#[cfg(unix)]
#[test]
fn a_folder_behind_links_of_this_machine_is_counted() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let way = |way: &str| VPath::local(dir.path().join(way)).expect("a local path");
    std::fs::create_dir_all(dir.path().join("real").join("sub")).expect("folders");
    std::fs::write(dir.path().join("real").join("sub").join("a"), [0; 10]).expect("a file");
    std::os::unix::fs::symlink("real", dir.path().join("first")).expect("a link");
    std::os::unix::fs::symlink(dir.path().join("first"), dir.path().join("second"))
        .expect("a link");
    let (folder, link) = (way("second").join("sub").expect("a name"), way("second"));
    let desk = Desk::new(Vfs::with_local());
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let _turn = desk.ask(vec![folder.clone(), link.clone()], Why::Asked, move |one| {
        let _ = tell.lock().expect("one teller").send(one);
    });
    let told = Heard(told).to_the_end();
    assert!(
        told.contains(&Counted::Done(folder, sum(10, 1, 0))),
        "{told:?}"
    );
    let is_unread = |one: &Counted| matches!(one, Counted::Done(path, sum) if *path == link && !sum.whole && sum.bytes == 0);
    assert!(told.iter().any(is_unread), "{told:?}");
}

/// How long a folder takes that is there, by a count alone, by the desk, and as a tree: one that the variable
/// `RF_UI_TEST_COUNTS` names, or 1,000 folders with 100 files each. It measures, and decides nothing: see
/// `stickers/tests/measure.rs`.
#[test]
#[ignore = "measures, and decides nothing"]
fn measure_how_long_a_count_takes() {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let top = std::env::var_os("RF_UI_TEST_COUNTS").map_or_else(
        || {
            for file in 0..100_000 {
                let folder = dir.path().join(format!("{}", file % 1_000));
                if file < 1_000 {
                    std::fs::create_dir(&folder).expect("a folder");
                }
                let file = std::fs::File::create(folder.join(format!("{file}.txt")));
                // With a size, and nothing in it that would fill the disk.
                file.and_then(|file| file.set_len(4)).expect("a file");
            }
            dir.path().to_owned()
        },
        PathBuf::from,
    );
    let top = VPath::local(top).expect("a local path");
    let vfs = Vfs::with_local();
    let never = CancelToken::new();
    let [mut alone, mut desks, mut trees] = [(); 3].map(|()| Times::default());
    let mut found = None;
    for _ in 0..7 {
        let counted = alone.of(|| count(&vfs, &top, &ALL, &never, &mut |_| {}));
        let counted = counted.expect("not stopped");
        assert_eq!(*found.get_or_insert(counted), counted);
        // One that knows nothing yet.
        let desk = Desk::new(vfs.clone());
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        desks.of(|| {
            let _turn = desk.ask(vec![top.clone()], Why::Asked, move |one| {
                let _ = tell.lock().expect("one teller").send(one);
            });
            let told = Receiver::iter(&told).find_map(|one| match one {
                Counted::Done(_, sum) => Some(sum),
                _ => None,
            });
            assert_eq!(told, Some(counted));
        });
        let gap = Duration::from_millis(100);
        let tree = trees.of(|| crate::usage::tree::grow(&vfs, &top, &never, gap, &mut |_| {}));
        assert!(!tree.expect("not stopped").is_empty());
    }
    println!("--- {found:?}");
    alone.tell("a count");
    desks.tell("by the desk");
    trees.tell("as a tree");
}
