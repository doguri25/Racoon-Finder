//! Which long jobs can run at the same time (XFER-02): what each works on, and on which disks that is.
//!
//! Two jobs that share a disk are done sooner one after the other than both at once: a disk that turns
//! spends its time going to and fro between them, and a card or a stick is as slow for both together
//! as for each in turn. Two that share none do not hold each other up.
//!
//! Whatever the setting, a job never overtakes one before it that works on the same items: a copy that
//! is deleted is copied first, and photos are converted before they go. Only what is done in a moment does
//! (a rename), and a copy that an app waits for. One item can have several paths (through a link, a second letter for one
//! network folder), so the disks are asked where each folder really is, and which.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::{FileId, Os, VPath, VolumeId};
use rf_vfs::{DiskId, NameFolding, Vfs, is_within};
use serde::{Deserialize, Serialize};

use crate::exec::Missing;
use crate::spec::{JobSpec, NewName, SymlinkMode, TransferMode};
use crate::undo::UndoRecord;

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

/// The most items of a copy that follows links of which it is asked whether they are links.
const MOST_LINKS: usize = 1_000;

/// How long the disks of a job may take to answer. Then the job counts as one with these items, by the
/// paths it was given, on disks that are not known.
pub(crate) const ANSWER: Duration = Duration::from_secs(5);

/// What a job works on, as far as another may be in its way.
#[derive(Clone, Debug, Default)]
pub(crate) struct Claims {
    /// `None` for a job that may work on anything.
    items: Option<Items>,
    /// Whether that is only since its items are in more folders than are told apart.
    is_wide: bool,
    /// `None` when a disk of the job is not known.
    disks: Option<BTreeSet<DiskId>>,
    /// Since when its disks are being asked, until they have answered.
    asked: Option<Instant>,
}

/// The paths of a job that its disks are to be asked about.
#[derive(Debug, Default)]
pub(crate) struct Paths {
    read: Vec<VPath>,
    written: Vec<VPath>,
    /// Whether what a link among `read` leads to is read in its place.
    follows: bool,
}

#[derive(Clone, Debug, Default)]
struct Items {
    read: Set,
    written: Set,
}

impl JobSpec {
    /// Whether the job works on something in `folder`, as far as its spec tells: a restore from the trash
    /// whose place there the system does not tell is known only to work where the items were. Names
    /// are told apart as the usual volumes of this system do.
    pub fn works_in(&self, folder: &VPath) -> bool {
        let folding = NameFolding::of(Os::CURRENT);
        let is_in = |path: &VPath| is_within(&path.outermost(), folder, folding);
        let local = |path: &Path| VPath::local(path).is_ok_and(|path| is_in(&path));
        match self {
            JobSpec::Transfer(transfer) => transfer
                .items
                .iter()
                .any(|item| is_in(&item.source) || is_in(&item.target)),
            JobSpec::Delete(delete) => delete.paths.iter().any(is_in),
            JobSpec::DeleteCopies(delete) => delete
                .copies
                .iter()
                .any(|copy| is_in(&copy.original) || is_in(&copy.made.path)),
            JobSpec::Rename { from, to } => is_in(from) || is_in(to),
            JobSpec::ComposeNames { items, .. } => items.iter().any(is_in),
            JobSpec::RenameMany { items, .. } => items.iter().any(|item| is_in(&item.path)),
            JobSpec::Create { parent, .. } | JobSpec::MakeFolders { parent, .. } => is_in(parent),
            JobSpec::MakeLink { links } => links.iter().any(|(_, at, _)| is_in(at)),
            JobSpec::Pack(pack) => pack.sources.iter().chain([&pack.target]).any(is_in),
            JobSpec::Convert(convert) => convert.sources.iter().any(is_in),
            JobSpec::Sync(sync) => is_in(&sync.left) || is_in(&sync.right),
            JobSpec::Dedupe(dedupe) => dedupe
                .alike
                .iter()
                .any(|alike| is_in(&alike.keep.path) || alike.go.iter().any(|go| is_in(&go.path))),
            JobSpec::Undo(UndoRecord::Trashed { items }) => items
                .iter()
                .any(|item| is_in(&item.original) || item.location.as_ref().is_some_and(is_in)),
            JobSpec::Undo(record) => record
                .paths()
                .is_some_and(|paths| paths.into_iter().any(is_in)),
            JobSpec::RestoreFromTrash { items } => items
                .iter()
                .any(|(item, to)| local(&item.location) || local(to)),
            JobSpec::DeleteFromTrash { items } => items.iter().any(|item| local(&item.location)),
        }
    }
}

impl Claims {
    /// What `spec` works on, and the paths to [`ask`](Self::ask) its disks about.
    pub(crate) fn of(spec: &JobSpec) -> (Claims, Paths) {
        let mut paths = Paths::default();
        let of_disk = |path: &VPath| path.outermost();
        match spec {
            JobSpec::Transfer(transfer) => {
                let sources = transfer.items.iter().map(|item| of_disk(&item.source));
                if transfer.mode == TransferMode::Move {
                    paths.written.extend(sources);
                } else {
                    paths.read.extend(sources);
                    paths.follows = transfer.options.symlinks == SymlinkMode::Follow;
                }
                let targets = transfer.items.iter().map(|item| of_disk(&item.target));
                paths.written.extend(targets);
            }
            JobSpec::Delete(delete) => paths.written.extend(delete.paths.iter().map(of_disk)),
            JobSpec::DeleteCopies(delete) => {
                for copy in &delete.copies {
                    paths.read.push(of_disk(&copy.original));
                    paths.written.push(of_disk(&copy.made.path));
                }
            }
            JobSpec::ComposeNames { items, .. } => {
                paths.written.extend(items.iter().map(of_disk));
            }
            JobSpec::RenameMany { items, .. } => {
                let new = |item: &NewName| item.path.parent()?.join(&item.name).ok();
                let ends = items
                    .iter()
                    .flat_map(|item| [Some(of_disk(&item.path)), new(item)]);
                paths.written.extend(ends.flatten());
            }
            JobSpec::MakeFolders { parent, names } => {
                let made = names.iter().filter_map(|name| parent.join(name).ok());
                paths.written.extend(made.map(|path| of_disk(&path)));
            }
            JobSpec::Pack(pack) => {
                paths.read.extend(pack.sources.iter().map(of_disk));
                paths.written.push(of_disk(&pack.target));
            }
            JobSpec::Convert(convert) => {
                paths.read.extend(convert.sources.iter().map(of_disk));
                // Something is made in their folders meanwhile, which nobody is to take along who
                // copies one of those.
                let made = convert.sources.iter().filter_map(|source| {
                    let name = source.file_name()?.to_string_lossy();
                    source.parent()?.join(format!(".rf-{name}")).ok()
                });
                paths.written.extend(made.map(|path| of_disk(&path)));
            }
            JobSpec::Sync(sync) => {
                let work = &sync.work;
                let made = work.folders.iter().map(|it| &it.to);
                let made = made.chain(work.copies.iter().map(|it| &it.to));
                let changed = made.chain(work.deletes.iter().map(|it| &it.path));
                let folding = NameFolding::of(Os::CURRENT);
                let mut writes = [false; 2];
                for path in changed {
                    let is_left = is_within(path, &sync.left, folding);
                    writes[usize::from(!is_left)] = true;
                }
                for (folder, writes) in [&sync.left, &sync.right].into_iter().zip(writes) {
                    let paths = if writes {
                        &mut paths.written
                    } else {
                        &mut paths.read
                    };
                    paths.push(of_disk(folder));
                }
            }
            JobSpec::Dedupe(dedupe) => {
                for alike in &dedupe.alike {
                    paths.read.push(of_disk(&alike.keep.path));
                    let go = alike.go.iter().map(|go| of_disk(&go.path));
                    paths.written.extend(go);
                }
            }
            JobSpec::Undo(record) => match record.paths() {
                Some(places) => paths.written.extend(places.into_iter().map(of_disk)),
                None => return Default::default(),
            },
            // The trash is on every disk.
            _ => return Default::default(),
        }
        let items = Items {
            read: paths.read.iter().collect(),
            written: paths.written.iter().collect(),
        };
        if items.read.is_too_wide() || items.written.is_too_wide() {
            let claims = Claims {
                is_wide: true,
                ..Claims::default()
            };
            return (claims, Paths::default());
        }
        let claims = Claims {
            items: Some(items),
            is_wide: false,
            disks: None,
            asked: Some(Instant::now()),
        };
        (claims, paths)
    }

    /// These claims with what the disks say of `paths`: which disks those are, and where the folders
    /// really are. It takes as long as they take to answer.
    #[must_use]
    pub(crate) fn ask(mut self, mut paths: Paths, vfs: &Vfs) -> Claims {
        self.asked = None;
        let Some(items) = &mut self.items else {
            return self;
        };
        let mut finder = Finder::new(vfs);
        if paths.follows {
            for path in 0..paths.read.len().min(MOST_LINKS) {
                if let Some(leads_to) = finder.link(&paths.read[path]) {
                    items.read.add(&leads_to);
                    paths.read.push(leads_to);
                }
            }
        }
        finder.find(&mut items.read, &paths.read);
        finder.find(&mut items.written, &paths.written);
        self.disks = disks_of(paths.read.into_iter().chain(paths.written), vfs);
        self
    }

    /// Whether its disks may answer yet.
    pub(crate) fn may_answer(&self) -> bool {
        self.asked.is_some_and(|since| since.elapsed() < ANSWER)
    }

    /// Whether a job with these claims waits for one before it with the claims `before`. A job whose
    /// claims are not known waits for every one, and every one for it, and so it is while the disks of
    /// one of the two may still answer. One that waits for a drive that is `missing` uses no disk
    /// meanwhile; one behind it that needs that drive waits with it.
    pub(crate) fn wait(
        own: Option<&Claims>,
        before: Option<&Claims>,
        missing: Option<&Missing>,
        scheduling: Scheduling,
    ) -> bool {
        let (Some(own), Some(before)) = (own, before) else {
            return true;
        };
        if scheduling == Scheduling::InOrder || own.may_answer() || before.may_answer() {
            return true;
        }
        let on_its_disk = match missing {
            Some(missing) => own.needs(missing),
            None => scheduling == Scheduling::Auto && own.shares_a_disk(before),
        };
        on_its_disk || own.meets(before)
    }

    /// Whether a job with these claims waits for one with the claims `before` that is before it in the lane
    /// beside its own: only where one changes what the other works on. A job that may work on anything (one
    /// on the trash) does not, but one with items in too many folders to tell does.
    pub(crate) fn wait_beside(own: Option<&Claims>, before: Option<&Claims>) -> bool {
        let (Some(own), Some(before)) = (own, before) else {
            return true;
        };
        let may_be_anything = |claims: &Claims| claims.items.is_none() && !claims.is_wide;
        if may_be_anything(own) || may_be_anything(before) {
            return false;
        }
        own.may_answer() || before.may_answer() || own.meets(before)
    }

    /// Whether the job works on one of the drives that are `missing`.
    fn needs(&self, missing: &Missing) -> bool {
        let Some(items) = &self.items else {
            return true;
        };
        let disks = self.disks.as_ref();
        if disks.is_some_and(|own| missing.disks.iter().any(|disk| own.contains(disk))) {
            return true;
        }
        // Without its drive, the system may say that an item is on the disk around it.
        let roots: Set = missing.roots.iter().collect();
        items.read.meets(&roots) || items.written.meets(&roots)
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
fn disks_of(paths: impl Iterator<Item = VPath>, vfs: &Vfs) -> Option<BTreeSet<DiskId>> {
    let paths: Vec<_> = paths.collect();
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

/// Finds out where folders really are.
struct Finder<'a> {
    vfs: &'a Vfs,
    /// The folders that were asked for what tells them.
    known: HashMap<VPath, Option<Folder>>,
}

impl Finder<'_> {
    fn new(vfs: &Vfs) -> Finder<'_> {
        Finder {
            vfs,
            known: HashMap::new(),
        }
    }

    /// What `path` leads to, if it is a link.
    fn link(&self, path: &VPath) -> Option<VPath> {
        let provider = self.vfs.provider(path).ok()?;
        let leads_to = provider.resolved(path)?;
        let own = provider.resolved(&path.parent()?)?.join(path.file_name()?);
        (own.ok()? != leads_to).then_some(leads_to)
    }

    /// Adds to `set`, which has `paths`, the other ways to the folders they are in.
    fn find(&mut self, set: &mut Set, paths: &[VPath]) {
        let folders: HashSet<_> = paths.iter().filter_map(VPath::parent).collect();
        for folder in &folders {
            self.find_one(set, folder);
        }
    }

    fn find_one(&mut self, set: &mut Set, folder: &VPath) -> Option<()> {
        let names = names_of(folder);
        let items = Arc::clone(set.folders.get(&names)?);
        let provider = self.vfs.provider(folder).ok()?;
        // Of a folder that is not there, the nearest one above it that is.
        let mut there = folder.clone();
        let mut missing = Vec::new();
        let mut place = loop {
            if let Some(place) = provider.resolved(&there) {
                break place;
            }
            missing.push(there.file_name()?.to_owned());
            there = there.parent()?;
        };
        let mut really = names_of(&place);
        really.extend(
            missing
                .iter()
                .rev()
                .map(|name| small(&name.to_string_lossy())),
        );
        // What is worked on in `place`.
        let first = really.get(names_of(&place).len()).cloned();
        if really != names {
            set.add_all(really, &items);
        }
        if let Some(id) = self.id(&place) {
            let inside = set.by_id.entry(id).or_default();
            match first {
                // It is not known yet which folder that will be, so all in it counts.
                Some(name) => inside.add_all(&Arc::new(HashSet::from([name]))),
                None => inside.add_all(&items),
            }
        }
        while let (Some(name), Some(above)) = (place.file_name(), place.parent()) {
            let name = small(&name.to_string_lossy());
            if let Some(id) = self.id(&above) {
                set.by_id.entry(id).or_default().further_in.insert(name);
            }
            place = above;
        }
        Some(())
    }

    fn id(&mut self, folder: &VPath) -> Option<Folder> {
        if let Some(known) = self.known.get(folder) {
            return *known;
        }
        let provider = self.vfs.provider(folder).ok();
        let entry = provider.and_then(|provider| provider.stat_target(folder).ok());
        let id = entry.and_then(|entry| entry.identity());
        self.known.insert(folder.clone(), id);
        id
    }
}

/// What tells a folder, whatever its path.
type Folder = (VolumeId, FileId);

/// The names of items in one folder. An empty one stands for all there are.
type Names = HashSet<String>;

fn have_one_in_common(some: &Names, others: &Names) -> bool {
    let all = |names: &Names| names.contains("");
    (all(some) && !others.is_empty())
        || (all(others) && !some.is_empty())
        || !some.is_disjoint(others)
}

/// What is worked on in a folder.
#[derive(Clone, Debug, Default)]
struct Inside {
    /// The items in it.
    items: Arc<Names>,
    /// The folders in it that there are items further down in.
    further_in: Names,
}

impl Inside {
    fn add_all(&mut self, items: &Arc<Names>) {
        add_all(&mut self.items, items);
    }

    fn meets(&self, other: &Inside) -> bool {
        have_one_in_common(&self.items, &other.items)
            || have_one_in_common(&self.items, &other.further_in)
            || have_one_in_common(&self.further_in, &other.items)
    }
}

fn add_all(known: &mut Arc<Names>, items: &Arc<Names>) {
    if known.is_empty() {
        *known = Arc::clone(items);
    } else if !Arc::ptr_eq(known, items) {
        Arc::make_mut(known).extend(items.iter().cloned());
    }
}

/// Items, by the names in their paths, and by the folders those are in where these are known. Upper and
/// lower case are the same here, as on most disks: where they are not, two jobs take turns that need
/// not.
#[derive(Clone, Debug, Default)]
struct Set {
    folders: HashMap<Vec<String>, Arc<Names>>,
    by_id: HashMap<Folder, Inside>,
}

impl<'a> FromIterator<&'a VPath> for Set {
    fn from_iter<T: IntoIterator<Item = &'a VPath>>(paths: T) -> Set {
        let mut set = Set::default();
        for path in paths {
            set.add(path);
        }
        set
    }
}

impl Set {
    fn add_all(&mut self, folder: Vec<String>, items: &Arc<Names>) {
        add_all(self.folders.entry(folder).or_default(), items);
    }

    fn add(&mut self, path: &VPath) {
        let mut names = names_of(path);
        let name = names.pop().unwrap_or_default();
        let known = Arc::make_mut(self.folders.entry(names).or_default());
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
        let by_id = |(folder, inside): (&Folder, &Inside)| {
            let there = other.by_id.get(folder);
            there.is_some_and(|there| inside.meets(there))
        };
        self.folders.iter().any(|(folder, names)| {
            let same = other.folders.get(folder);
            other.holds(folder) || same.is_some_and(|others| have_one_in_common(names, others))
        }) || other.folders.keys().any(|folder| self.holds(folder))
            || self.by_id.iter().any(by_id)
    }
}

fn small(name: &str) -> String {
    name.to_lowercase()
}

fn names_of(path: &VPath) -> Vec<String> {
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
    use crate::{
        Alike, ConvertSpec, CreatedItem, DedupeAct, DedupeSpec, DeleteMethod, DeleteSpec,
        ErrorPolicy, TransferOptions, TransferSpec, TrashedItem,
    };
    use rf_vfs::Lock;
    use rf_vfs::convert::What;

    fn path(of: &str) -> VPath {
        let base = if cfg!(windows) { "C:/" } else { "/" };
        VPath::local(format!("{base}{of}")).unwrap()
    }

    /// The claims of a job that reads `read`, changes `written` and is on `disks`.
    fn claims(read: &[&str], written: &[&str], disks: &[&str]) -> Claims {
        let set = |items: &[&str]| {
            let paths: Vec<_> = items.iter().map(|item| path(item)).collect();
            paths.iter().collect()
        };
        Claims {
            asked: None,
            is_wide: false,
            items: Some(Items {
                read: set(read),
                written: set(written),
            }),
            disks: Some(disks.iter().map(|disk| DiskId::new(*disk)).collect()),
        }
    }

    fn waits(own: &Claims, before: &Claims, scheduling: Scheduling) -> bool {
        let waits = Claims::wait(Some(own), Some(before), None, scheduling);
        // Which of the two is before the other changes nothing.
        assert_eq!(
            Claims::wait(Some(before), Some(own), None, scheduling),
            waits,
            "{own:?} {before:?}"
        );
        waits
    }

    /// Two jobs may keep one file, but none runs beside one that takes away what it keeps.
    #[test]
    fn a_job_of_files_alike_claims_what_stays_and_what_goes() {
        let file = |of: &str| CreatedItem {
            path: path(of),
            is_dir: false,
            size: 1,
            modified: None,
            identity: None,
        };
        let job = JobSpec::Dedupe(Box::new(DedupeSpec {
            alike: vec![Alike {
                keep: file("a/keep"),
                go: vec![file("b/one"), file("c/two")],
            }],
            act: DedupeAct::Trash,
            errors: ErrorPolicy::Continue,
            resumed: false,
        }));
        let (_, paths) = Claims::of(&job);
        assert_eq!(paths.read, [path("a/keep")]);
        assert_eq!(paths.written, [path("b/one"), path("c/two")]);
        for folder in ["a", "b", "c"] {
            assert!(job.works_in(&path(folder)));
        }
        assert!(!job.works_in(&path("d")));
    }

    /// A job that makes folders is in the way of one that works on any of them, and of no other in the
    /// folder they are in. What no folder can be called is none of them.
    #[test]
    fn a_job_that_makes_folders_claims_each_of_them() {
        let job = JobSpec::MakeFolders {
            parent: path("d"),
            names: ["a", "../b", "c"].map(Into::into).to_vec(),
        };
        let (claims, paths) = Claims::of(&job);
        assert_eq!(
            (paths.read.len(), &*paths.written),
            (0, &[path("d/a"), path("d/c")][..])
        );
        assert!(claims.items.is_some());
        assert!(job.works_in(&path("d")) && !job.works_in(&path("e")));
        let made = vec![path("d/a"), path("d/c")];
        for record in [
            UndoRecord::FoldersMade { at: made.clone() },
            UndoRecord::FoldersRemoved { at: made.clone() },
        ] {
            let undo = JobSpec::Undo(record);
            assert_eq!(Claims::of(&undo).1.written, made);
            assert!(undo.works_in(&path("d")) && !undo.works_in(&path("e")));
        }
    }

    #[test]
    fn a_job_tells_whether_it_works_in_a_folder() {
        let delete = |of: &str| {
            JobSpec::Delete(DeleteSpec {
                paths: vec![path("home/a"), path(of)],
                method: DeleteMethod::Trash,
                errors: ErrorPolicy::Continue,
                retried: false,
            })
        };
        let usb = path("Volumes/USB");
        assert!(delete("Volumes/USB/photos/1.jpg").works_in(&usb));
        assert!(delete("Volumes/USB").works_in(&usb));
        assert!(!delete("Volumes/USB 2/1.jpg").works_in(&usb));
        assert!(!delete("Volumes").works_in(&usb));

        // What it reads counts as what it writes, and what is in an archive as the archive.
        let inside = VPath::archive(&path("Volumes/USB/a.zip"));
        let inside = inside.join("in.txt").unwrap();
        let copy = |from: &VPath, to: &str| {
            let options = TransferOptions::default();
            let from = std::slice::from_ref(from);
            let spec = TransferSpec::into_dir(TransferMode::Copy, from, &path(to), options);
            JobSpec::Transfer(spec.unwrap())
        };
        assert!(copy(&inside, "home").works_in(&usb));
        assert!(copy(&path("home/b"), "Volumes/USB").works_in(&usb));
        assert!(!copy(&path("home/b"), "tmp").works_in(&usb));

        let renamed = |of: &str| {
            JobSpec::Undo(UndoRecord::Renamed {
                from: path(of).join("old").unwrap(),
                to: path(of).join("new").unwrap(),
            })
        };
        assert!(renamed("Volumes/USB").works_in(&usb));
        assert!(!renamed("home").works_in(&usb));
        // Another spelling of the folder, where the system takes it for the same.
        let same = NameFolding::of(Os::CURRENT).ignores_case();
        assert_eq!(delete("volumes/usb/1.jpg").works_in(&usb), same);

        // Where the system put an item is not always known; where it was is.
        let trashed = |of: &str| {
            JobSpec::Undo(UndoRecord::Trashed {
                items: vec![TrashedItem {
                    original: path(of),
                    location: None,
                    stamp: None,
                }],
            })
        };
        assert!(trashed("Volumes/USB/a").works_in(&usb));
        assert!(!trashed("home/a").works_in(&usb));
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
        let asking = |since: Instant| Claims {
            asked: Some(since),
            ..claims(&["d/1"], &["d/2/1"], &["d"])
        };
        let long_ago = Instant::now().checked_sub(ANSWER).unwrap();
        for scheduling in [Auto, Together, InOrder] {
            for missing in [None, Some(&Missing::default())] {
                assert!(Claims::wait(None, Some(&on_c), missing, scheduling));
                assert!(Claims::wait(Some(&on_c), None, missing, scheduling));
            }
            assert!(waits(&Claims::default(), &on_c, scheduling));
            assert!(waits(&asking(Instant::now()), &on_c, scheduling));
        }
        assert!(!waits(&asking(long_ago), &on_c, Together));
    }

    #[test]
    fn a_job_waits_for_a_drive_together_with_those_that_need_it() {
        use Scheduling::{Auto, InOrder, Together};
        let before = claims(&["a/y"], &["stick/y"], &["a", "stick"]);
        let missing = Missing {
            roots: vec![path("stick")],
            disks: vec![DiskId::new("stick")],
        };
        let waits = |own: &Claims| {
            let waits = |how| Claims::wait(Some(own), Some(&before), Some(&missing), how);
            assert!(waits(InOrder));
            assert_eq!(waits(Auto), waits(Together), "{own:?}");
            waits(Auto)
        };
        // It uses no disk meanwhile, but still works on its items.
        assert!(!waits(&claims(&["a/x"], &["b/x"], &["a", "b"])));
        assert!(waits(&claims(&[], &["a/y"], &["a"])));
        // On the drive, or on another part of it.
        assert!(waits(&claims(&["stick/x"], &["b/x"], &["stick", "b"])));
        assert!(waits(&claims(&["other/x"], &["b/x"], &["stick", "b"])));
        // Where the drive was the system sees another disk, or none.
        assert!(waits(&claims(&["b/x"], &["stick/x"], &["b", "root"])));
        let unknown = |items: &[&str]| Claims {
            disks: None,
            ..claims(&[], items, &[])
        };
        assert!(waits(&unknown(&["stick/deep/x"])));
        assert!(!waits(&unknown(&["sticky/x"])));
    }

    /// Two folders with other names than their own: `link` leads to `real`.
    #[cfg(unix)]
    #[test]
    fn an_item_is_known_by_every_way_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("real/a/b")).unwrap();
        std::os::unix::fs::symlink(base.join("real/a"), base.join("link")).unwrap();
        let vfs = Vfs::with_local();
        let at = |path: &str| VPath::local(base.join(path)).unwrap();
        let written = |items: &[&str]| {
            let paths = Paths {
                written: items.iter().map(|item| at(item)).collect(),
                ..Paths::default()
            };
            let items = Items {
                written: paths.written.iter().collect(),
                ..Items::default()
            };
            let claims = Claims {
                is_wide: false,
                items: Some(items),
                disks: None,
                asked: None,
            };
            claims.ask(paths, &vfs)
        };
        let meets = |own: &str, other: &str, by_names: bool| {
            let (mut own, other) = (written(&[own]), written(&[other]));
            let both = waits(&own, &other, Scheduling::Together);
            // By the folders alone, as where no path tells: two letters for one network folder.
            let items = own.items.as_mut().unwrap();
            items.written.folders.clear();
            assert_eq!(waits(&own, &other, Scheduling::Together), both);
            // By the names alone, where the disk gives its folders no numbers.
            let mut own = written(&["link/x"]);
            own.items.as_mut().unwrap().written.by_id.clear();
            assert_eq!(waits(&own, &other, Scheduling::Together), by_names);
            both
        };
        // The item itself, what it is in, something in it.
        assert!(meets("link/x", "real/a/x", true));
        assert!(meets("link/x", "real/a", true));
        assert!(meets("link/x", "real/a/x/in/it", true));
        assert!(meets("link/b/not/there", "real/a/b/not/there", false));
        assert!(!meets("link/x", "real/a/y", false));
        assert!(!meets("link/x", "real/x", false));
        assert!(!meets("link/b/x", "real/a/x", true));
        // What a link that is followed leads to is read.
        let read = |follows| {
            let paths = Paths {
                read: vec![at("link")],
                written: Vec::new(),
                follows,
            };
            let items = Items {
                read: paths.read.iter().collect(),
                ..Items::default()
            };
            let claims = Claims {
                is_wide: false,
                items: Some(items),
                disks: None,
                asked: None,
            };
            claims.ask(paths, &vfs)
        };
        let changed = written(&["real/a/b"]);
        assert!(waits(&read(true), &changed, Scheduling::Together));
        assert!(!waits(&read(false), &changed, Scheduling::Together));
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

    fn converting(sources: Vec<VPath>) -> Claims {
        let (mut claims, _) = Claims::of(&JobSpec::Convert(ConvertSpec {
            sources,
            what: What::Text,
            together: false,
            tail: String::new(),
            lock: Lock::None,
            errors: ErrorPolicy::Continue,
        }));
        claims.asked = None;
        claims
    }

    /// Nobody copies or packs a folder with what is half made in it.
    #[test]
    fn a_folder_in_which_files_are_made_is_not_copied_meanwhile() {
        let making = converting(vec![path("a/b/x"), path("a/b/y")]);
        let beside = |read: &[&str], written: &[&str]| {
            let other = claims(read, written, &[]);
            let waits = Claims::wait_beside(Some(&other), Some(&making));
            assert_eq!(
                Claims::wait_beside(Some(&making), Some(&other)),
                waits,
                "{read:?} {written:?}"
            );
            waits
        };
        assert!(beside(&["a/b"], &["c/b"]));
        assert!(beside(&["a"], &["c/a"]));
        assert!(!beside(&["a/b/x"], &["c/x"]));
        assert!(!beside(&["a/b/z"], &["c/z"]));
        assert!(!beside(&[], &["a/b/z"]));
        assert!(!beside(&["a/c"], &["c/c"]));
        let others = converting(vec![path("a/b/z")]);
        assert!(!waits(&making, &others, Scheduling::Together));
    }

    /// What is converted out of a great many folders is not deleted before it was read.
    #[test]
    fn a_job_with_items_in_too_many_folders_waits_for_those_beside_it() {
        let many = (0..=MOST_FOLDERS).map(|at| path(&format!("{at}/x")));
        let wide = converting(many.collect());
        let delete = claims(&[], &["1/x"], &[]);
        let trash = Claims::default();
        for (one, other, waits) in [
            (&wide, &delete, true),
            (&wide, &wide, true),
            (&wide, &trash, false),
            (&delete, &trash, false),
        ] {
            assert_eq!(Claims::wait_beside(Some(one), Some(other)), waits);
            assert_eq!(Claims::wait_beside(Some(other), Some(one)), waits);
        }
        assert!(waits(&wide, &delete, Scheduling::Together));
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
