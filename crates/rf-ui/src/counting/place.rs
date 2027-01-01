//! Where the folders are that are to be counted: on which disk, and under which name when no link is in
//! the way.
//!
//! A link in a path may lead to another disk, and that one may not answer. So the links are followed one
//! at a time ([`first_link`]): what keeps the place that each leads to is known by its name before
//! anything there is touched, and whoever goes on there waits until nobody else reads on that disk.

use std::borrow::Cow;
use std::ffi::OsString;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

use rf_core::VPath;
use rf_platform::DiskId;

use super::kept::key_of;
use crate::path_key::any_holder;

/// How many links a path may have, so that links that lead round and round come to an end.
pub(super) const MOST_LINKS: u8 = 40;

/// What the system says of the disk of a folder.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    /// What keeps it.
    pub(super) keeper: PathBuf,
    pub(super) disk: Option<DiskId>,
    /// It is a disk of this machine.
    pub(super) local: bool,
}

/// Where a folder is, without the links in its path that are known of by now.
#[derive(Clone)]
pub(super) struct Way {
    pub(super) to: VPath,
    /// How many links were followed for it.
    pub(super) links: u8,
}

/// Where something is that is read, and what keeps it, as far as that is known.
#[derive(Clone)]
pub(super) struct Spot {
    /// That of the folder it is in, or its own where it stands for itself.
    pub(super) way: Way,
    /// Its name in that folder. It is not known whether it is a link.
    pub(super) name: Option<OsString>,
    pub(super) keeper: PathBuf,
    pub(super) disk: Option<DiskId>,
}

impl Spot {
    pub(super) fn real(&self) -> VPath {
        let folder = &self.way.to;
        let named = self.name.as_ref().and_then(|name| folder.join(name).ok());
        named.unwrap_or_else(|| folder.clone())
    }

    pub(super) fn lane(&self) -> Lane<'_> {
        Lane(&self.keeper, self.disk.as_ref())
    }
}

/// Where folders are that are in one folder and, by their names, on one volume: they are on one disk.
pub(super) struct Place {
    /// The folder they are in, as it was named; itself, where there is one that stands for itself.
    folder: VPath,
    way: Way,
    /// What keeps them, by the names in the way.
    keeper: PathBuf,
    /// What the system says of it, once it was asked.
    seen: Option<Seen>,
}

impl Place {
    pub(super) fn new(folder: VPath, keeper: PathBuf) -> Place {
        let way = Way {
            to: folder.clone(),
            links: 0,
        };
        Place {
            folder,
            way,
            keeper,
            seen: None,
        }
    }

    pub(super) fn folder(&self) -> &VPath {
        &self.folder
    }

    pub(super) fn is_seen(&self) -> bool {
        self.seen.is_some()
    }

    /// Where `folder`, one of them, is.
    pub(super) fn spot(&self, folder: &VPath) -> Spot {
        let Lane(keeper, disk) = self.lane();
        let is_in_it = *folder != self.folder;
        let name = folder.file_name().filter(|_| is_in_it);
        Spot {
            way: self.way.clone(),
            name: name.map(ToOwned::to_owned),
            keeper: keeper.to_owned(),
            disk: disk.cloned(),
        }
    }

    /// `keeper` keeps them by their names.
    pub(super) fn kept_by(&mut self, keeper: PathBuf) {
        self.keeper = keeper;
    }

    /// A link led to what `keeper` keeps.
    pub(super) fn leads(&mut self, way: Way, keeper: PathBuf) {
        self.way = way;
        self.keeper = keeper;
    }

    /// There is no link in the way any more, and the system has said what disk it is.
    pub(super) fn saw(&mut self, way: Way, seen: Seen) {
        self.way = way;
        self.seen = Some(seen);
    }

    /// What tells its disk from another.
    pub(super) fn lane(&self) -> Lane<'_> {
        match &self.seen {
            Some(seen) => Lane(&seen.keeper, seen.disk.as_ref()),
            None => Lane(&self.keeper, None),
        }
    }

    /// Whether all of them are in the folder with the key `root`, by either name or as what is on the
    /// volume with that top.
    pub(super) fn is_in(&self, root: &str) -> bool {
        is_in(&self.folder, root) || is_in(&self.way.to, root) || self.lane().is_of(root)
    }

    /// Whether one of them may be the folder with the key `root` itself.
    pub(super) fn may_have(&self, root: &str) -> bool {
        let above = root.rfind(MAIN_SEPARATOR).map(|end| &root[..end]);
        let is_above = |folder: &VPath| above.is_some_and(|above| *key_of(folder) == *above);
        is_above(&self.folder) || is_above(&self.way.to)
    }
}

/// What tells the disk of something from another: what keeps it, and the disk if it is known.
#[derive(Clone, Copy)]
pub(super) struct Lane<'a>(&'a Path, Option<&'a DiskId>);

impl Lane<'_> {
    pub(super) fn is(self, other: Lane<'_>) -> bool {
        self.0.as_os_str() == other.0.as_os_str() || (self.1.is_some() && self.1 == other.1)
    }

    /// Whether the folder with the key `root` is the top of the volume.
    pub(super) fn is_of(self, root: &str) -> bool {
        // A drive of Windows is written in one case here and in another there.
        let keeper = self.0.to_str();
        keeper.is_some_and(|keeper| keeper.eq_ignore_ascii_case(root))
    }
}

/// Whether `folder` is the folder with the key `root`, or in it.
pub(super) fn is_in(folder: &VPath, root: &str) -> bool {
    any_holder(folder, |key| key == root) || *key_of(folder) == *root
}

/// What is in the path of a folder.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Met {
    /// A link. Without it, the folder is this.
    Link(VPath),
    /// A folder that is not to be entered, before any link.
    Shut,
    Nothing,
}

/// Looks for the first link in the path of `folder`, whose own name counts too. `target` says where the
/// link at a path leads, and nothing of what is no link; `is_shut` whether a folder is not to be entered.
/// Nothing behind the first of either is looked at.
pub(super) fn first_link(
    folder: &VPath,
    target: impl Fn(&Path) -> Option<PathBuf>,
    is_shut: impl Fn(&VPath) -> bool,
) -> Met {
    let mut at = PathBuf::new();
    let mut parts = folder.as_local().unwrap_or(Path::new("")).components();
    while let Some(part) = parts.next() {
        at.push(part);
        if !matches!(part, Component::Normal(_)) {
            continue;
        }
        if let Some(target) = target(&at) {
            at.pop();
            let to = VPath::local(at.join(target).join(parts.as_path()));
            // Windows has addresses that have no name here. The system has to follow those by itself.
            return to.map_or(Met::Nothing, Met::Link);
        }
        if VPath::local(&at).is_ok_and(|at| is_shut(&at)) {
            return Met::Shut;
        }
    }
    Met::Nothing
}

/// What `folder`, which is `from` or in it, is called when `from` is called `to`.
pub(super) fn renamed<'a>(folder: &'a VPath, from: &VPath, to: &VPath) -> Cow<'a, VPath> {
    if from == to {
        return Cow::Borrowed(folder);
    }
    let rest = folder
        .as_local()
        .zip(from.as_local())
        .and_then(|(folder, from)| folder.strip_prefix(from).ok());
    let named = rest
        .zip(to.as_local())
        .and_then(|(rest, to)| VPath::local(to.join(rest)).ok());
    named.map_or(Cow::Borrowed(folder), Cow::Owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top() -> PathBuf {
        std::env::temp_dir().join("placed")
    }

    fn path(way: &str) -> PathBuf {
        way.split('/').fold(top(), |path, name| path.join(name))
    }

    fn at(way: &str) -> VPath {
        VPath::local(path(way)).expect("a local path")
    }

    /// The links below the folder of the test, with what is written in them.
    fn target(links: &[(&str, PathBuf)]) -> impl Fn(&Path) -> Option<PathBuf> {
        let links: Vec<_> = links
            .iter()
            .map(|(way, to)| (path(way), to.clone()))
            .collect();
        move |asked| {
            let found = links.iter().find(|(link, _)| link == asked);
            found.map(|(_, to)| to.clone())
        }
    }

    #[test]
    fn the_first_link_in_a_path_is_taken_out_of_it() {
        let links = [
            ("a/whole", path("b/c")),
            ("a/beside", PathBuf::from("d")),
            ("a/up", ["..", "..", "e"].iter().collect()),
            ("b/c/next", path("f")),
        ];
        let first = |way: &str| first_link(&at(way), target(&links), |_| false);
        assert_eq!(first("a/whole/x/y"), Met::Link(at("b/c/x/y")));
        assert_eq!(first("a/whole/next/y"), Met::Link(at("b/c/next/y")));
        assert_eq!(first("a/beside/x"), Met::Link(at("a/d/x")));
        assert_eq!(first("a/beside"), Met::Link(at("a/d")));
        let above = VPath::local(top().with_file_name("e").join("x")).expect("a local path");
        assert_eq!(first("a/up/x"), Met::Link(above));
        assert_eq!(first("a/other/x"), Met::Nothing);
    }

    #[test]
    fn nothing_is_looked_at_behind_what_is_shut() {
        let links = [("a/link", path("b")), ("shut/link", path("b"))];
        let target = target(&links);
        let asked = std::cell::RefCell::new(Vec::new());
        let first = |way: &str| {
            asked.borrow_mut().clear();
            let target = |path: &Path| {
                asked.borrow_mut().push(path.to_path_buf());
                target(path)
            };
            first_link(&at(way), target, |folder| *folder == at("shut"))
        };
        assert_eq!(first("shut/link/x"), Met::Shut);
        assert_eq!(asked.borrow().last(), Some(&path("shut")));
        assert_eq!(first("a/link/shut"), Met::Link(at("b/shut")));
        assert_eq!(asked.borrow().last(), Some(&path("a/link")));
    }

    #[test]
    fn a_folder_below_has_the_name_of_the_one_it_is_in() {
        let (from, to) = (at("a/link"), at("b"));
        assert_eq!(*renamed(&at("a/link/x/y"), &from, &to), at("b/x/y"));
        assert_eq!(*renamed(&from, &from, &to), to);
        assert_eq!(*renamed(&at("a/link/x"), &from, &from), at("a/link/x"));
    }

    #[test]
    fn what_is_in_a_folder_is_known_by_either_name_or_by_its_volume() {
        let mut place = Place::new(at("one/link"), path("one"));
        let key = |way: &str| key_of(&at(way));
        assert!(place.is_in(&key("one")) && place.is_in(&key("one/link")));
        assert!(!place.is_in(&key("usb")) && !place.is_in(&key("one/link/a")));
        assert!(place.may_have(&key("one/link/a")) && !place.may_have(&key("one/a")));
        let way = Way {
            to: at("usb/b"),
            links: 1,
        };
        place.leads(way, path("usb"));
        for root in ["one/link", "usb", "usb/b"] {
            assert!(place.is_in(&key(root)), "{root}");
        }
        assert!(place.may_have(&key("usb/b/a")));
        assert_eq!(place.spot(&at("one/link/x")).real(), at("usb/b/x"));
        assert_eq!(place.spot(&at("one/link")).real(), at("usb/b"));
    }
}
