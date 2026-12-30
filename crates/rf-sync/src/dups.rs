//! Files that are alike, wherever they are in the folders that were asked for (DUP-01, DUP-02), and
//! which of them go when one of each stays ([`pick`]). Nothing here changes anything.
//!
//! All but one of a [`Group`] may be deleted by whoever asked. So a group never has two paths of one
//! file in it, and what could not be read, or changed as it was, is counted ([`Missed`]) and in none.

mod gather;
mod hash;
mod known;

use std::time::SystemTime;

use rf_core::{Error, ErrorKind, FileId, Os, Scheme, VPath, VolumeId};
use rf_vfs::{CancelToken, NameFolding, Vfs, is_within, name_text};

use crate::read::MOST;

/// What two files must have in common to be alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum By {
    /// Every byte.
    Content,
    /// The name, but for its case and the form of its letters, and the size.
    NameAndSize,
    /// The name alone.
    Name,
}

/// Where to look, and for what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    /// One may be in another, or be there twice: what is in it is looked at once.
    pub folders: Vec<VPath>,
    pub by: By,
    /// Files smaller than this are left out; 0 takes the empty ones in.
    pub least: u64,
    /// Folders that are not entered, whatever is asked: the trash. Those that a drive has in its top
    /// folder are known by their names and need not be here.
    pub never: Vec<VPath>,
    /// Folders that are not entered from one above them: the system's. One of `folders` that is one of
    /// them, or in one, is looked through all the same.
    pub system: Vec<VPath>,
    /// `system` and the insides of programs (`.git`, an app of macOS) are looked through too.
    pub everything: bool,
}

/// How far a search is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// It reads the folders; `items` of them all so far.
    Reading { items: u64 },
    /// It looks at the files that may be alike: it is done with `files` of `of`, and with `bytes` of the
    /// `of_bytes` that are in them. What need not be read is done with too.
    Comparing {
        files: u64,
        of: u64,
        bytes: u64,
        of_bytes: u64,
    },
}

/// A file as it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub path: VPath,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub identity: Option<(VolumeId, FileId)>,
    /// How many other names of the same file were found that would be in the group as well (hard links,
    /// or the same folder reached twice).
    pub other_names: usize,
    /// Its content is with a cloud drive's server alone: whoever reads it fetches it.
    pub online: bool,
}

/// Files that are alike: two at least, no two of them the same file, in the order of [`Ask::folders`]
/// and of one folder by their paths in natural order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub files: Vec<File>,
}

impl Group {
    /// The bytes of all but the largest one.
    pub fn spare(&self) -> u64 {
        let sizes = self.files.iter().map(|file| file.size);
        let largest = sizes.clone().max().unwrap_or_default();
        sizes.fold(0, u64::saturating_add) - largest
    }
}

/// What was not looked at, or not to its end, and so is in no group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Missed {
    /// The folders that could not be read, and the top folders of other drives, which are not entered
    /// from the drive they are mounted on ([`ErrorKind::CrossesDevices`]).
    pub folders: usize,
    /// The files that could not be read.
    pub files: usize,
    /// The files that changed between the list and the end of reading them.
    pub changing: usize,
    /// With [`By::Content`], the files whose content is with a cloud drive's server alone: reading them
    /// would fetch them.
    pub online: usize,
    /// The first few of the `folders` and `files`, with why.
    pub some: Vec<(VPath, ErrorKind)>,
}

/// What a search found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dups {
    /// The one with the most to spare first.
    pub groups: Vec<Group>,
    /// Where each of [`Ask::folders`] is in the paths of the groups: one that was asked for by a link may
    /// have been come upon in another one.
    pub folders: Vec<VPath>,
    pub missed: Missed,
    /// How many files were looked at, those that were `missed` once they were compared among them, and
    /// each name of a file for itself. Those that [`Ask`] leaves out are not.
    pub files: u64,
}

/// Why there was no search, or none to its end.
#[derive(Debug)]
pub enum Refused {
    NoFolder,
    /// This one is no folder of a disk: an archive's, or a collection.
    NotADisk(VPath),
    /// This one is the trash or in it.
    Trash(VPath),
    /// There are more than [`MOST`] items in all the folders.
    TooMany,
    /// This one of the folders cannot be read, or was gone before the end.
    Io(VPath, Box<Error>),
    Cancelled,
}

/// Looks for files that are alike in the folders of `ask` and all that is below them. Links are no
/// files and are not followed, and neither are other drives gone into that are mounted below.
pub fn find(
    ask: &Ask,
    vfs: &Vfs,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<Dups, Refused> {
    find_up_to(ask, vfs, cancel, tell, MOST)
}

fn find_up_to(
    ask: &Ask,
    vfs: &Vfs,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
    most: usize,
) -> Result<Dups, Refused> {
    let first = ask.folders.first().ok_or(Refused::NoFolder)?;
    if let Some(folder) = ask.folders.iter().find(|it| it.scheme() != Scheme::Local) {
        return Err(Refused::NotADisk(folder.clone()));
    }
    let disk = vfs
        .provider(first)
        .map_err(|error| Refused::Io(first.clone(), Box::new(error)))?;
    let mut found = gather::gather(ask, &*disk, cancel, tell, most)?;
    let alike = hash::alike(&mut found, cancel, tell)?;
    Ok(found.into_dups(&alike))
}

/// Which of the files of a group are to stay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Keep {
    /// The one that was changed first; of several the first in the group.
    Oldest,
    /// The one that was changed last; of several the first in the group.
    Newest,
    /// The one whose path has the fewest letters; of several the first in the group.
    ShortestPath,
    /// All that are in this folder.
    In(VPath),
}

/// Which files of `group` go when only what `keep` says stays: never all of them; none when it says
/// nothing of the group. By time, one whose time is not known stays: it may be the one.
pub fn pick(group: &Group, keep: &Keep) -> Vec<bool> {
    let files = &group.files;
    let times = || files.iter().map(|file| file.modified).enumerate();
    let known = || times().filter_map(|(at, time)| Some((time?, at)));
    let one = match keep {
        Keep::Oldest => known().min(),
        // The last of all, and the first of those.
        Keep::Newest => known().max_by_key(|&(time, at)| (time, std::cmp::Reverse(at))),
        Keep::ShortestPath => {
            let shortest = (0..files.len()).min_by_key(|&at| letters(&files[at].path));
            return (0..files.len()).map(|at| Some(at) != shortest).collect();
        }
        Keep::In(folder) => {
            let folding = NameFolding::of(Os::CURRENT);
            let outside = |file: &File| !is_within(&file.path, folder, folding);
            let goes: Vec<bool> = files.iter().map(outside).collect();
            let says_nothing = goes.iter().all(|&goes| goes);
            return if says_nothing {
                vec![false; goes.len()]
            } else {
                goes
            };
        }
    };
    times()
        .map(|(at, time)| time.is_some() && one.is_some_and(|(_, stays)| stays != at))
        .collect()
}

/// How long `path` is to whoever reads it: a letter in its parts, as macOS may write it, is one.
fn letters(path: &VPath) -> usize {
    let text = path.as_local().map(|path| {
        let text = name_text(path.as_os_str(), NameFolding::CaseAndForm);
        text.chars().count()
    });
    text.unwrap_or_else(|| path.to_uri().chars().count())
}

#[cfg(test)]
mod tests;
