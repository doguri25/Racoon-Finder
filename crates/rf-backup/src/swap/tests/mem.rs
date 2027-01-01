//! A disk in memory that stops at a step as a killed program does, loses what was not synced as a power
//! loss does, fails where it is told to, and has a folder that is away for some steps, as one on a server
//! can be.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::super::disk::{Disk, Is, is_missing};

/// What is done to the disk. The first three leave it as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    What,
    Names,
    Read,
    Put,
    Make,
    Rename,
    Remove,
    Sync,
}

type Entries = BTreeMap<OsString, usize>;

#[derive(Clone)]
enum Node {
    File(Vec<u8>),
    /// What is in it, and what is once the power was gone.
    Folder(Entries, Entries),
    Link,
}

/// Whether the step of this number fails, which does this to that.
pub type Fails = Rc<dyn Fn(usize, Op, &Path) -> bool>;

#[derive(Clone)]
pub struct Mem {
    /// The first is the root. One that is in no folder any more stays here.
    nodes: RefCell<Vec<Node>>,
    /// All that was asked, and what changed the disk.
    asked: Cell<usize>,
    changed: Cell<usize>,
    /// The change at which the program is killed.
    kill: Cell<Option<usize>>,
    dead: Cell<bool>,
    fails: RefCell<Fails>,
    /// A folder that is away, and the steps for which it is.
    away: RefCell<(PathBuf, Range<usize>)>,
}

impl Mem {
    /// A disk with these folders and nothing in them.
    pub fn new(folders: &[&str]) -> Mem {
        let mem = Mem {
            nodes: RefCell::new(vec![Node::Folder(Entries::new(), Entries::new())]),
            asked: Cell::new(0),
            changed: Cell::new(0),
            kill: Cell::new(None),
            dead: Cell::new(false),
            fails: RefCell::new(Rc::new(|_, _, _| false)),
            away: RefCell::new((PathBuf::new(), 0..0)),
        };
        for folder in folders {
            mem.make(Path::new(folder)).expect("made");
        }
        mem.lose(|_| false);
        mem
    }

    /// The program starts anew on the disk as it is, and is not stopped.
    pub fn restart(&self) {
        self.asked.set(0);
        self.changed.set(0);
        self.kill.set(None);
        self.dead.set(false);
        *self.fails.borrow_mut() = Rc::new(|_, _, _| false);
        self.away.borrow_mut().1 = 0..0;
    }

    /// The program starts anew, and is killed at the change of this number.
    pub fn restart_and_kill_at(&self, step: usize) {
        self.restart();
        self.kill.set(Some(step));
    }

    pub fn restart_with(&self, fails: Fails) {
        self.restart();
        *self.fails.borrow_mut() = fails;
    }

    /// The program starts anew, and `folder` is away for `steps`: what is asked of it is answered as if
    /// there were nothing, and not as a failure.
    pub fn restart_without(&self, folder: &Path, steps: Range<usize>) {
        self.restart();
        *self.away.borrow_mut() = (folder.to_owned(), steps);
    }

    pub fn was_killed(&self) -> bool {
        self.dead.get()
    }

    /// How much was asked of it since the start.
    pub fn asked(&self) -> usize {
        self.asked.get()
    }

    /// The folders with something in them that a power loss would take.
    pub fn unsynced(&self) -> Vec<usize> {
        let nodes = self.nodes.borrow();
        let is_unsynced =
            |at: &usize| matches!(&nodes[*at], Node::Folder(now, kept) if now != kept);
        (0..nodes.len()).filter(is_unsynced).collect()
    }

    /// The power goes: of each folder that `is_lost` says, what was not synced is gone.
    pub fn lose(&self, is_lost: impl Fn(usize) -> bool) {
        for (at, node) in self.nodes.borrow_mut().iter_mut().enumerate() {
            if let Node::Folder(now, kept) = node {
                let to = if is_lost(at) { kept } else { now }.clone();
                *node = Node::Folder(to.clone(), to);
            }
        }
    }

    /// Writes as another program does, which nothing stops.
    pub fn write(&self, path: &Path, bytes: Option<&[u8]>) {
        let file = bytes.map(|bytes| self.add(Node::File(bytes.to_vec())));
        self.entry(path, file).expect("a folder");
    }

    /// Puts a link at `path`.
    pub fn link(&self, path: &Path) {
        let link = self.add(Node::Link);
        self.entry(path, Some(link)).expect("a folder");
    }

    /// The file at `path`, whatever is to fail.
    pub fn file(&self, path: &Path) -> Option<Vec<u8>> {
        match &self.nodes.borrow()[self.find(path)?] {
            Node::File(bytes) => Some(bytes.clone()),
            _ => None,
        }
    }

    fn add(&self, node: Node) -> usize {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(node);
        nodes.len() - 1
    }

    fn find(&self, path: &Path) -> Option<usize> {
        let nodes = self.nodes.borrow();
        path.components().try_fold(0, |at, name| match &nodes[at] {
            Node::Folder(now, _) => now.get(name.as_os_str()).copied(),
            _ => None,
        })
    }

    /// Has `to` at `path`, or nothing.
    fn entry(&self, path: &Path, to: Option<usize>) -> io::Result<()> {
        let folder = self.find(path.parent().expect("not the root"));
        let name = path.file_name().expect("a name").to_owned();
        match &mut self.nodes.borrow_mut()[folder.ok_or(io::ErrorKind::NotFound)?] {
            Node::Folder(now, _) => match to {
                Some(to) => now.insert(name, to),
                None => now.remove(&name),
            },
            _ => return Err(io::ErrorKind::NotADirectory.into()),
        };
        Ok(())
    }

    /// Whether the next step is done: `Err` when it fails, or the program is dead, and `NotFound` in a
    /// folder that is away.
    fn step(&self, op: Op, path: &Path) -> io::Result<()> {
        if self.dead.get() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let asked = self.asked.replace(self.asked.get() + 1);
        if !matches!(op, Op::What | Op::Names | Op::Read) {
            let changed = self.changed.replace(self.changed.get() + 1);
            if self.kill.get() == Some(changed) {
                self.dead.set(true);
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        let fails = self.fails.borrow().clone();
        if fails(asked, op, path) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let (folder, steps) = &*self.away.borrow();
        if steps.contains(&asked) && path.starts_with(folder) {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    }
}

impl Disk for Mem {
    fn what(&self, path: &Path) -> io::Result<Option<Is>> {
        match self.step(Op::What, path) {
            Err(error) if is_missing(&error) => return Ok(None),
            step => step?,
        }
        let nodes = self.nodes.borrow();
        Ok(self.find(path).map(|at| match nodes[at] {
            Node::File(_) => Is::File,
            Node::Folder(..) => Is::Folder,
            Node::Link => Is::Other,
        }))
    }

    fn names(&self, folder: &Path) -> io::Result<Vec<OsString>> {
        self.step(Op::Names, folder)?;
        let at = self.find(folder).ok_or(io::ErrorKind::NotFound)?;
        match &self.nodes.borrow()[at] {
            Node::Folder(now, _) => Ok(now.keys().cloned().collect()),
            _ => Err(io::ErrorKind::NotADirectory.into()),
        }
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.step(Op::Read, path)?;
        match &self.nodes.borrow()[self.find(path).ok_or(io::ErrorKind::NotFound)?] {
            Node::File(bytes) => Ok(bytes.clone()),
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    fn put(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let was_dead = self.dead.get();
        if let Err(error) = self.step(Op::Put, path) {
            // What was written beside it stays when the program is killed in the middle of it.
            if self.dead.get() && !was_dead {
                let mut beside = path.file_name().expect("a name").to_owned();
                beside.push(OsStr::new(".tmp"));
                let half = bytes[..bytes.len() / 2].to_vec();
                let _ = self.entry(
                    &path.with_file_name(beside),
                    Some(self.add(Node::File(half))),
                );
            }
            return Err(error);
        }
        let file = self.add(Node::File(bytes.to_vec()));
        self.entry(path, Some(file))
    }

    fn make(&self, folder: &Path) -> io::Result<()> {
        self.step(Op::Make, folder)?;
        let mut path = PathBuf::new();
        for name in folder {
            path.push(name);
            if self.find(&path).is_none() {
                let made = self.add(Node::Folder(Entries::new(), Entries::new()));
                self.entry(&path, Some(made))?;
            }
        }
        Ok(())
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step(Op::Rename, from)?;
        let at = self.find(from).ok_or(io::ErrorKind::NotFound)?;
        assert!(self.find(to).is_none(), "nothing is renamed over another");
        self.entry(from, None)?;
        self.entry(to, Some(at))
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        match self.step(Op::Remove, path) {
            // There is nothing to remove, as far as it knows.
            Err(error) if is_missing(&error) => return Ok(()),
            step => step?,
        }
        let Some(at) = self.find(path) else {
            return Ok(());
        };
        if matches!(&self.nodes.borrow()[at], Node::Folder(now, _) if !now.is_empty()) {
            return Err(io::ErrorKind::DirectoryNotEmpty.into());
        }
        self.entry(path, None)
    }

    fn sync(&self, folder: &Path) {
        if self.step(Op::Sync, folder).is_err() {
            return;
        }
        if let Some(at) = self.find(folder)
            && let Node::Folder(now, kept) = &mut self.nodes.borrow_mut()[at]
        {
            kept.clone_from(now);
        }
    }
}
