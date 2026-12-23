//! Which long jobs can run at the same time (XFER-02): what each works on, and on which disks that is.
//!
//! Two jobs that share a disk are done sooner one after the other than both at once: a disk that turns
//! spends its time going to and fro between them, and a card or a stick is as slow for both together
//! as for each in turn. Two that share none do not hold each other up.
//!
//! Whatever the setting, a job never overtakes one before it that works on the same items: a copy that
//! is deleted is copied first.

use std::collections::{BTreeSet, HashMap, HashSet};

use rf_core::VPath;
use rf_vfs::{DiskId, Vfs};
use serde::{Deserialize, Serialize};

use crate::spec::{JobSpec, TransferMode};

/// Which long jobs run at the same time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scheduling {
    /// Those on different disks at the same time, those that share one in order.
    #[default]
    Auto,
    /// Up to four at the same time, whatever disks they are on.
    Together,
    /// One at a time.
    InOrder,
}

/// The most long jobs that run at the same time.
pub(crate) const MOST_TOGETHER: usize = 4;

/// The most folders a job is asked for its disks in, and the most its items are told apart in: one
/// with items in more takes turns with every other.
const MOST_FOLDERS: usize = 64;

/// The most items of a job in one folder that are told apart: of one with more, the whole folder
/// counts.
const MOST_ITEMS: usize = 10_000;

/// What a job works on, as far as another may be in its way.
#[derive(Clone, Debug, Default)]
pub(crate) struct Claims {
    /// `None` for a job that may work on anything.
    items: Option<Items>,
    /// `None` when a disk of the job is not known.
    disks: Option<BTreeSet<DiskId>>,
}

#[derive(Clone, Debug, Default)]
struct Items {
    read: Set,
    written: Set,
}

impl Claims {
    /// What `spec` works on, its disks not known yet, and the paths to [`Claims::ask_disks`] about.
    pub(crate) fn of(spec: &JobSpec) -> (Claims, Vec<VPath>) {
        let mut items = Items::default();
        let mut paths = Vec::new();
        let mut note = |set: &mut Set, path: &VPath| {
            let path = path.outermost();
            set.add(&path);
            paths.push(path);
        };
        match spec {
            JobSpec::Transfer(transfer) => {
                for item in &transfer.items {
                    let taken = transfer.mode == TransferMode::Move;
                    let from = if taken {
                        &mut items.written
                    } else {
                        &mut items.read
                    };
                    note(from, &item.source);
                    note(&mut items.written, &item.target);
                }
            }
            JobSpec::Delete(delete) => {
                for path in &delete.paths {
                    note(&mut items.written, path);
                }
            }
            JobSpec::DeleteCopies(delete) => {
                for copy in &delete.copies {
                    note(&mut items.read, &copy.original);
                    note(&mut items.written, &copy.made.path);
                }
            }
            JobSpec::Pack(pack) => {
                for path in &pack.sources {
                    note(&mut items.read, path);
                }
                note(&mut items.written, &pack.target);
            }
            // What an undo does depends on what is there by then, and the trash is on every disk.
            _ => return Default::default(),
        }
        if items.read.is_too_wide() || items.written.is_too_wide() {
            return Default::default();
        }
        let items = Some(items);
        (Claims { items, disks: None }, paths)
    }

    /// Adds the disks of `paths`. It takes as long as they take to answer.
    pub(crate) fn ask_disks(&mut self, paths: Vec<VPath>, vfs: &Vfs) {
        if self.items.is_some() {
            self.disks = disks_of(paths, vfs);
        }
    }

    /// Whether a job with these claims waits for one before it with the claims `before`. A job whose
    /// claims are not known waits for every one, and every one for it. One that is `away`, waiting for
    /// a drive that went away, uses no disk meanwhile.
    pub(crate) fn wait(
        own: Option<&Claims>,
        before: Option<&Claims>,
        away: bool,
        scheduling: Scheduling,
    ) -> bool {
        let (Some(own), Some(before)) = (own, before) else {
            return true;
        };
        match scheduling {
            Scheduling::InOrder => true,
            Scheduling::Auto => (!away && own.shares_a_disk(before)) || own.meets(before),
            Scheduling::Together => own.meets(before),
        }
    }

    fn shares_a_disk(&self, other: &Claims) -> bool {
        match (&self.disks, &other.disks) {
            (Some(own), Some(other)) => !own.is_disjoint(other),
            _ => true,
        }
    }

    /// Whether one of the two changes something the other works on, or something in that or around it.
    fn meets(&self, other: &Claims) -> bool {
        let (Some(own), Some(other)) = (&self.items, &other.items) else {
            return true;
        };
        own.written.meets(&other.written)
            || own.written.meets(&other.read)
            || own.read.meets(&other.written)
    }
}

/// The disks of `paths`; `None` when one is not known.
fn disks_of(paths: Vec<VPath>, vfs: &Vfs) -> Option<BTreeSet<DiskId>> {
    // An item may itself be where a disk is mounted. Of many, only the folders they are in are asked.
    let each = paths.len() <= MOST_FOLDERS;
    let mut asked = HashSet::new();
    for path in paths {
        let folder = path.parent();
        if each || folder.is_none() {
            asked.insert(path);
        }
        asked.extend(folder);
        if asked.len() > 2 * MOST_FOLDERS {
            return None;
        }
    }
    let disk = |path: &VPath| vfs.provider(path).ok()?.disk(path);
    asked.iter().map(disk).collect()
}

/// Items, by the names in their paths. Upper and lower case are the same here, as on most disks: where
/// they are not, two jobs take turns that need not.
#[derive(Clone, Debug, Default)]
struct Set {
    folders: HashMap<Vec<String>, HashSet<String>>,
}

impl Set {
    fn add(&mut self, path: &VPath) {
        let mut names = names_of(path);
        let name = names.pop().unwrap_or_default();
        let known = self.folders.entry(names).or_default();
        if known.len() < MOST_ITEMS {
            known.insert(name);
        } else {
            // No name is a folder's own: the whole folder.
            known.insert(String::new());
        }
    }

    fn is_too_wide(&self) -> bool {
        self.folders.len() > MOST_FOLDERS
    }

    /// Whether the folder with the names `folder` is one of the items, or in one.
    fn holds(&self, folder: &[String]) -> bool {
        let mut above = (0..folder.len()).map(|at| (&folder[..at], &folder[at]));
        above.any(|(above, name)| {
            let known = self.folders.get(above);
            known.is_some_and(|names| names.contains(name) || names.contains(""))
        })
    }

    /// Whether an item of one of the two is one of the other, or in one.
    fn meets(&self, other: &Set) -> bool {
        self.folders.iter().any(|(folder, names)| {
            let same = other.folders.get(folder);
            other.holds(folder)
                || same.is_some_and(|others| {
                    names.contains("") || others.contains("") || !names.is_disjoint(others)
                })
        }) || other.folders.keys().any(|folder| self.holds(folder))
    }
}

fn names_of(path: &VPath) -> Vec<String> {
    let small = |name: &str| name.to_lowercase();
    if let Some(local) = path.as_local() {
        let names = local.components();
        return names
            .map(|name| small(&name.as_os_str().to_string_lossy()))
            .collect();
    }
    let place = format!("{}://{}", path.scheme(), path.authority().unwrap_or(""));
    let names = path.segments().unwrap_or_default().iter();
    std::iter::once(place)
        .chain(names.map(|name| small(name)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(of: &str) -> VPath {
        let base = if cfg!(windows) { "C:/" } else { "/" };
        VPath::local(format!("{base}{of}")).unwrap()
    }

    /// The claims of a job that reads `read`, changes `written` and is on `disks`.
    fn claims(read: &[&str], written: &[&str], disks: &[&str]) -> Claims {
        let set = |items: &[&str]| {
            let mut set = Set::default();
            for item in items {
                set.add(&path(item));
            }
            set
        };
        Claims {
            items: Some(Items {
                read: set(read),
                written: set(written),
            }),
            disks: Some(disks.iter().map(|disk| DiskId::new(*disk)).collect()),
        }
    }

    fn waits(own: &Claims, before: &Claims, scheduling: Scheduling) -> bool {
        let waits = Claims::wait(Some(own), Some(before), false, scheduling);
        // Which of the two is before the other changes nothing.
        assert_eq!(
            Claims::wait(Some(before), Some(own), false, scheduling),
            waits,
            "{own:?} {before:?}"
        );
        waits
    }

    #[test]
    fn jobs_that_share_no_disk_run_together() {
        use Scheduling::{Auto, InOrder, Together};
        let from_a_to_b = claims(&["a/x"], &["b/x"], &["a", "b"]);
        let from_a_to_c = claims(&["a/y"], &["c/y"], &["a", "c"]);
        let on_c = claims(&["c/1"], &["c/2/1"], &["c"]);
        let unknown = Claims {
            disks: None,
            ..claims(&["d/1"], &["d/2/1"], &[])
        };
        assert!(!waits(&from_a_to_b, &on_c, Auto));
        assert!(waits(&from_a_to_b, &from_a_to_c, Auto));
        assert!(waits(&from_a_to_b, &unknown, Auto));
        for other in [&on_c, &from_a_to_c, &unknown] {
            assert!(!waits(&from_a_to_b, other, Together));
            assert!(waits(&from_a_to_b, other, InOrder));
        }
        // One whose claims are not known yet, and one that may do anything.
        for scheduling in [Auto, Together, InOrder] {
            for away in [false, true] {
                assert!(Claims::wait(None, Some(&on_c), away, scheduling));
                assert!(Claims::wait(Some(&on_c), None, away, scheduling));
            }
            assert!(waits(&Claims::default(), &on_c, scheduling));
        }
        // One that waits for its drive uses no disk, but still works on its items.
        let away = |own, before| Claims::wait(Some(own), Some(before), true, Auto);
        assert!(!away(&from_a_to_b, &from_a_to_c) && !away(&from_a_to_b, &unknown));
        assert!(away(&claims(&[], &["a/y"], &["a"]), &from_a_to_c));
    }

    #[test]
    fn a_job_waits_for_one_that_works_on_its_items() {
        let before = claims(&["a/x"], &["b/x"], &[]);
        let meets = |read: &[&str], written: &[&str]| {
            waits(&claims(read, written, &[]), &before, Scheduling::Together)
        };
        // Both read it.
        assert!(!meets(&["a/x"], &["c/x"]));
        assert!(!meets(&["a"], &["c/a"]));
        // Next to it.
        assert!(!meets(&["a/y"], &["b/y"]));
        assert!(!meets(&[], &["a/xy", "a/w/x"]));
        // What is read is changed: itself, something in it, what it is in.
        assert!(meets(&[], &["a/x"]));
        assert!(meets(&[], &["a/x/in/it"]));
        assert!(meets(&[], &["a"]));
        // What is made is read, changed or made as well.
        assert!(meets(&["b/x"], &["c/x"]));
        assert!(meets(&["b"], &["c/b"]));
        assert!(meets(&["b/x/in/it"], &["c/it"]));
        assert!(meets(&["d/x"], &["b/X"]));
    }

    #[test]
    fn a_folder_with_too_many_items_counts_whole() {
        let mut many = claims(&[], &[], &[]);
        let items = many.items.as_mut().unwrap();
        for i in 0..=MOST_ITEMS {
            items.written.add(&path(&format!("a/b/{i}")));
        }
        for (written, meets) in [
            ("a/b/none of them", true),
            ("a/b/none of them/in it", true),
            ("a/b", true),
            ("a", true),
            ("a/c", false),
            ("a/c/1", false),
        ] {
            let other = claims(&[], &[written], &[]);
            assert_eq!(
                waits(&other, &many, Scheduling::Together),
                meets,
                "{written}"
            );
        }
    }
}
