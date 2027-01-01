//! What of a place is not searched ([`Outs`]), by the names in the paths alone.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use rf_core::Os;
use rf_vfs::{NameFolding, fold_name};
use xxhash_rust::xxh3::Xxh3Default;

use crate::names::raw;
use crate::places::LeaveOut;
use crate::store::{Item, ItemKind};

/// It goes up when the same lists leave out something else.
const RULES: u32 = 1;

/// How names are told apart on the disks of this system.
pub(crate) const FOLDING: NameFolding = NameFolding::of(Os::CURRENT);

/// What of `path` is below `folder`, as a disk tells names apart by `folding`: nothing for `folder` itself.
/// `None` if it is elsewhere.
pub(crate) fn below(path: &Path, folder: &Path, folding: NameFolding) -> Option<PathBuf> {
    let mut parts = path.components();
    for above in folder.components() {
        let (above, part) = (above.as_os_str(), parts.next()?.as_os_str());
        if above != part && fold_name(above, folding) != fold_name(part, folding) {
            return None;
        }
    }
    Some(parts.as_path().to_path_buf())
}

/// What is left out of one place.
#[derive(Debug, Default)]
pub(crate) struct Outs {
    /// The whole place is.
    all: bool,
    /// The folders that are left out with all that is in them, each by its [`key`].
    folders: HashSet<String>,
    /// The folders that those are in.
    above: HashSet<String>,
    /// The folders that are items, and whose insides are left out, by their folded names.
    names: HashSet<String>,
    /// The same by what the name ends in.
    packages: Vec<String>,
}

impl Outs {
    /// `more` are the folders that the user does not want to be searched.
    pub(crate) fn new(root: &Path, rules: &LeaveOut, more: &[PathBuf]) -> Outs {
        let fold = |name: &OsStr| fold_name(name, FOLDING);
        let mut outs = Outs {
            names: rules.names.iter().map(|name| fold(name)).collect(),
            packages: rules.packages.clone(),
            ..Outs::default()
        };
        for folder in rules.folders.iter().chain(more) {
            outs.all |= below(root, folder, FOLDING).is_some();
            let Some(way) = below(folder, root, FOLDING).filter(|way| way != Path::new("")) else {
                continue;
            };
            outs.folders.insert(key(&way));
            outs.above.extend(way.parent().map(key));
        }
        outs
    }

    /// Whether nothing of the place is searched.
    pub(crate) fn is_all(&self) -> bool {
        self.all
    }

    /// Whether the item at `way`, a path from the top folder, is left out, by itself or with a folder above.
    pub(crate) fn has(&self, way: &Path) -> bool {
        if self.all || self.folders.is_empty() {
            return self.all;
        }
        let mut key = String::new();
        way.components().any(|part| {
            push(&mut key, part);
            self.folders.contains(&key)
        })
    }

    /// Whether the item at `way` is not to be looked at: it is left out, or in a folder that is not entered.
    pub(crate) fn hides(&self, way: &Path) -> bool {
        let mut above = way.parent().into_iter().flat_map(Path::components);
        self.has(way) || above.any(|part| !self.enters(part.as_os_str()))
    }

    /// Whether a folder below the one at `way` is left out.
    pub(crate) fn has_below(&self, way: &Path) -> bool {
        let key = key(way);
        let mut folders = self.folders.iter();
        folders.any(|folder| folder.starts_with(&key) && *folder != key)
    }

    /// Takes out of `items`, which are in the folder at `way`, those that are left out.
    pub(crate) fn sift(&self, way: &Path, items: &mut Vec<Item>) {
        if self.all {
            items.clear();
        }
        let folder = key(way);
        if self.above.contains(&folder) {
            items.retain(|item| {
                let mut key = folder.clone();
                push(&mut key, Component::Normal(&item.name));
                !self.folders.contains(&key)
            });
        }
    }

    /// Whether what is in a folder of that name is searched.
    pub(crate) fn enters(&self, name: &OsStr) -> bool {
        let ending = Path::new(name).extension();
        let is_package = ending.is_some_and(|ending| {
            let mut packages = self.packages.iter();
            packages.any(|package| ending.eq_ignore_ascii_case(package))
        });
        !is_package && !self.names.contains(&fold_name(name, FOLDING))
    }

    /// Whether it is a folder that is searched: one whose content is with a cloud alone is not, for reading
    /// it would fetch that.
    pub(crate) fn enters_item(&self, item: &Item) -> bool {
        item.kind == ItemKind::Folder && !item.away && self.enters(&item.name)
    }
}

/// The names of a path from the top folder, folded, each with a 0 behind it.
fn key(way: &Path) -> String {
    let mut key = String::new();
    for part in way.components() {
        push(&mut key, part);
    }
    key
}

fn push(key: &mut String, part: Component<'_>) {
    key.push_str(&fold_name(part.as_os_str(), FOLDING));
    key.push('\0');
}

/// The rules as a number: a snapshot that was made by others is not used. The folders of the user are not
/// among them, for with one more or less the rest is as good: see [`folders_of`].
pub(crate) fn rules_of(rules: &LeaveOut) -> u64 {
    let lists = [
        rules.folders.iter().map(|it| raw(it.as_os_str())).collect(),
        rules.names.iter().map(|it| raw(it)).collect(),
        rules
            .packages
            .iter()
            .map(|it| it.clone().into_bytes())
            .collect(),
    ];
    digest_of(RULES, lists)
}

/// Those of the `folders` of the user that are in the place at `root`, as a number.
pub(crate) fn folders_of(root: &Path, folders: &[PathBuf]) -> u64 {
    let ways = folders.iter().filter_map(|it| below(it, root, FOLDING));
    digest_of(0, [ways.map(|way| raw(way.as_os_str())).collect()])
}

/// The order of a list says nothing, nor does what it has twice.
fn digest_of<const COUNT: usize>(begin: u32, lists: [Vec<Vec<u8>>; COUNT]) -> u64 {
    let mut digest = Xxh3Default::new();
    digest.update(&begin.to_le_bytes());
    for mut list in lists {
        list.sort();
        list.dedup();
        digest.update(&(list.len() as u64).to_le_bytes());
        for one in list {
            digest.update(&(one.len() as u64).to_le_bytes());
            digest.update(&one);
        }
    }
    digest.digest()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn top() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"T:\top" } else { "/top" })
    }

    fn rules() -> LeaveOut {
        LeaveOut {
            folders: vec![top().join("system"), top().join("me").join("data")],
            names: vec!["node_modules".into()],
            packages: vec!["app".to_owned()],
        }
    }

    fn way(names: &[&str]) -> PathBuf {
        names.iter().collect()
    }

    #[test]
    fn a_folder_goes_with_all_that_is_in_it() {
        let outs = Outs::new(&top(), &rules(), &[top().join("me").join("private")]);
        for gone in [
            &["system"][..],
            &["system", "a", "b"],
            &["me", "data", "a"],
            &["me", "private"],
        ] {
            assert!(outs.has(&way(gone)), "{gone:?}");
        }
        for stays in [&["me"][..], &["systems"], &["me", "system"], &["data"]] {
            assert!(!outs.has(&way(stays)), "{stays:?}");
        }
        assert!(!outs.is_all());
        assert!(outs.has_below(&way(&["me"])) && !outs.has_below(&way(&["system"])));
        let is_one_name = FOLDING.ignores_case();
        assert_eq!(outs.has(&way(&["System", "a"])), is_one_name);
    }

    #[test]
    fn a_folder_by_its_name_stays_and_only_what_is_in_it_goes() {
        let outs = Outs::new(&top(), &rules(), &[]);
        assert!(!outs.hides(&way(&["web", "node_modules"])));
        assert!(outs.hides(&way(&["web", "node_modules", "a"])));
        assert!(!outs.hides(&way(&["Some.APP"])));
        assert!(outs.hides(&way(&["Some.APP", "a", "b"])));
        assert!(!outs.enters("Some.APP".as_ref()) && outs.enters("app".as_ref()));
    }

    #[test]
    fn a_place_in_a_folder_that_is_left_out_has_nothing() {
        for folder in [top(), top().parent().unwrap().to_path_buf()] {
            let outs = Outs::new(&top(), &LeaveOut::default(), &[folder]);
            assert!(outs.is_all() && outs.has(&way(&["a"])));
        }
        let elsewhere = top().parent().unwrap().join("other");
        assert!(!Outs::new(&top(), &LeaveOut::default(), &[elsewhere]).is_all());
    }

    #[test]
    fn a_listing_loses_just_what_is_left_out() {
        let outs = Outs::new(&top(), &rules(), &[]);
        let folder = |name: &str| Item {
            name: name.into(),
            kind: ItemKind::Folder,
            size: 0,
            modified: None,
            created: None,
            hidden: false,
            away: false,
        };
        let left = |at: &[&str]| -> Vec<OsString> {
            let mut items = ["data", "system", "a"].map(folder).to_vec();
            outs.sift(&way(at), &mut items);
            items.into_iter().map(|item| item.name).collect()
        };
        assert_eq!(left(&[]), ["data", "a"]);
        assert_eq!(left(&["me"]), ["system", "a"]);
        assert_eq!(left(&["you"]), ["data", "system", "a"]);
    }

    #[test]
    fn the_order_of_the_rules_says_nothing() {
        let mut other = rules();
        other.folders.reverse();
        assert_eq!(rules_of(&rules()), rules_of(&other));
        other.folders.pop();
        assert_ne!(rules_of(&rules()), rules_of(&other));
        // The same words in another list are another rule.
        let (mut name, mut package) = (LeaveOut::default(), LeaveOut::default());
        name.names.push("app".into());
        package.packages.push("app".to_owned());
        assert_ne!(rules_of(&name), rules_of(&package));
    }
}
