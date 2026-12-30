//! Folders that a walk is to know when it comes upon them.

use std::collections::HashMap;

use rf_core::{FileId, Os, VPath, VolumeId};
use rf_vfs::{NameFolding, Provider, fold_name, is_within};

/// Folders that are known again by whatever way a walk comes upon them, each by its place among them: by
/// the number their disk has for them, and by the path without a link in it.
///
/// Neither is enough. A folder that is mounted twice has two such paths. The lists of Windows have no
/// numbers, and Linux gives a folder of a FAT or exFAT disk a new one when it has not looked at it for a
/// while.
#[derive(Debug, Default)]
pub(super) struct Known {
    by_number: HashMap<(VolumeId, FileId), usize>,
    /// By the folded name, so that only what may be one of them is looked at closely.
    by_name: HashMap<String, Vec<(VPath, usize)>>,
}

const FOLDING: NameFolding = NameFolding::of(Os::CURRENT);

impl Known {
    pub(super) fn of(folders: &[VPath], disk: &dyn Provider) -> Known {
        let mut known = Known::default();
        for (at, folder) in folders.iter().enumerate() {
            known.add(at, real(disk, folder), number(disk, folder));
        }
        known
    }

    /// Those of `folders` that are in no other one of them. A walk that comes upon one of the rest went
    /// into the one around it, since that was asked for: `/bin`, say, which leads to `/usr/bin`.
    pub(super) fn outermost(folders: &[VPath], disk: &dyn Provider) -> Known {
        let real: Vec<VPath> = folders.iter().map(|folder| real(disk, folder)).collect();
        let is_in = |one: &VPath, other: &VPath| is_within(one, other, FOLDING);
        let mut known = Known::default();
        for (at, path) in real.iter().enumerate() {
            let is_in_another = |other| is_in(path, other) && !is_in(other, path);
            if !real.iter().any(is_in_another) {
                known.add(at, path.clone(), number(disk, path));
            }
        }
        known
    }

    /// Adds the folder at `path`, which has no link in it.
    pub(super) fn add(&mut self, at: usize, path: VPath, number: Option<(VolumeId, FileId)>) {
        if let Some(number) = number {
            self.by_number.entry(number).or_insert(at);
        }
        self.by_name.entry(key(&path)).or_default().push((path, at));
    }

    /// Which of them the folder at `path` is. `number` is what was told of it, if any, and `real` gives a
    /// path without a link in it.
    pub(super) fn find(
        &self,
        disk: &dyn Provider,
        path: &VPath,
        number: Option<(VolumeId, FileId)>,
        real: impl Fn(&VPath) -> VPath,
    ) -> Option<usize> {
        if let Some(at) = number.and_then(|number| self.by_number.get(&number)) {
            return Some(*at);
        }
        let alike = self.by_name.get(&key(path))?;
        is_one_of(alike, disk, path, &real(path), FOLDING)
    }
}

/// Which of `alike`, folders of one name, the folder at `path` is, which is at `real` without a link in it.
fn is_one_of(
    alike: &[(VPath, usize)],
    disk: &dyn Provider,
    path: &VPath,
    real: &VPath,
    folding: NameFolding,
) -> Option<usize> {
    if let Some((_, at)) = alike.iter().find(|(known, _)| known == real) {
        return Some(*at);
    }
    let now = number(disk, path);
    let is_it = |(known, _): &&(VPath, usize)| match (now, number(disk, known)) {
        (Some(now), Some(known)) => now == known,
        // Two names that differ in their case may be two folders, but nothing says so.
        _ => is_within(real, known, folding) && is_within(known, real, folding),
    };
    alike.iter().find(is_it).map(|(_, at)| *at)
}

/// A name that is the same for the one folder, however its disk tells names apart.
fn key(path: &VPath) -> String {
    fold_name(
        path.file_name().unwrap_or_default(),
        NameFolding::CaseAndForm,
    )
}

/// `folder` without a link in its path.
pub(super) fn real(disk: &dyn Provider, folder: &VPath) -> VPath {
    disk.resolved(folder).unwrap_or_else(|| folder.clone())
}

/// The number the disk has for `folder`, or for what it leads to.
fn number(disk: &dyn Provider, folder: &VPath) -> Option<(VolumeId, FileId)> {
    disk.stat_target(folder).ok()?.identity()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use rf_vfs::LocalProvider;

    use super::*;

    /// As macOS and Windows compare names, on a disk that tells their case apart.
    #[test]
    fn two_folders_whose_names_differ_in_case_are_two() {
        let root = tempfile::tempdir().unwrap();
        let path = |name: &str| VPath::local(root.path().join(name)).unwrap();
        for name in ["Bin", "bin"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        let known = [(path("Bin"), 7)];
        let find = |path: &VPath| is_one_of(&known, &LocalProvider, path, path, NameFolding::Case);
        assert_eq!(find(&path("Bin")), Some(7));
        assert_eq!(find(&path("bin")), None);
        // Neither is there to be asked.
        assert_eq!(find(&path("BIN")), Some(7));
    }
}
