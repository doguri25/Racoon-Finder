//! What a change of an archive means for each item of its list.
//!
//! A change names what the user sees: a file, a folder. The list has more: a second item of the same
//! name that the last one hides, what macOS put there for itself and the app leaves out, and folders
//! that only the names of what is in them tell of.

use std::collections::HashMap;
use std::io;

use rf_vfs::{CancelToken, Changes};

use crate::index::{Item, NodeId, ROOT, Shape, Tree, is_double, is_mac_file};

/// The folder in which a zip of macOS keeps what only macOS has of its items.
const MAC: &str = "__MACOSX";
/// What such a double has in front of the name of its item.
const DOUBLE: &str = "._";

/// What becomes of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    Stays,
    Goes,
    /// It gets these names, on the way to it from the root of the archive.
    Moves(Vec<String>),
}

/// What becomes of all.
#[derive(Debug)]
pub(crate) struct Fates {
    /// By the place in the list.
    pub(crate) of: Vec<Fate>,
    /// The folders that stay with nothing in them that would tell of them: they need an item of
    /// their own now. A folder comes before the ones in it.
    pub(crate) bare: Vec<Vec<String>>,
}

impl Fates {
    /// What `changes` do to `items`, which are shown as `shape` says. A path that is not there is
    /// `NotFound`.
    pub(crate) fn of(
        items: &[Item],
        shape: Shape,
        changes: &Changes,
        cancel: &CancelToken,
    ) -> io::Result<Fates> {
        if changes.gone.is_empty() && changes.renamed.is_empty() {
            return Ok(Fates {
                of: vec![Fate::Stays; items.len()],
                bare: Vec::new(),
            });
        }
        // What is left out of a listing is in the archive all the same.
        let whole = Shape {
            hide_mac_files: false,
            ..shape
        };
        let (tree, nodes) = Tree::with_nodes(items, whole, cancel)?;
        let changing = Changing::new(&tree, changes)?;
        let mut of = Vec::with_capacity(items.len());
        for (at, &node) in nodes.iter().enumerate() {
            if at.is_multiple_of(1024) && cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            of.push(match node {
                None => Fate::Stays,
                Some(node) => {
                    let fate = match changing.fate(node) {
                        Fate::Stays if shape.hide_mac_files => changing.with_its_item(node),
                        fate => fate,
                    };
                    let stays = changes.unseen_stays
                        && shape.hide_mac_files
                        && fate == Fate::Goes
                        && changing.is_unseen(node);
                    if stays { Fate::Stays } else { fate }
                }
            });
        }
        let bare = changing.bare(&nodes, &of, shape.hide_mac_files);
        Ok(Fates { of, bare })
    }
}

/// The nodes that a change names, and what becomes of them.
struct Changing<'a> {
    tree: &'a Tree,
    said: HashMap<NodeId, Fate>,
}

impl<'a> Changing<'a> {
    fn new(tree: &'a Tree, changes: &Changes) -> io::Result<Changing<'a>> {
        let mut said = HashMap::new();
        let gone = changes.gone.iter().map(|path| (path, None));
        let renamed = changes.renamed.iter().map(|(path, to)| (path, Some(to)));
        for (path, to) in gone.chain(renamed) {
            let names = path.segments().unwrap_or_default();
            let node = tree
                .find(names.iter().map(String::as_str))
                .filter(|&node| node != ROOT)
                .ok_or(io::ErrorKind::NotFound)?;
            let to = to.map(|to| to.segments().unwrap_or_default().to_vec());
            said.insert(node, to.map_or(Fate::Goes, Fate::Moves));
        }
        Ok(Changing { tree, said })
    }

    /// What becomes of `node`: what is said of it, or of the nearest folder above it that something
    /// is said of.
    fn fate(&self, node: NodeId) -> Fate {
        let mut below = Vec::new();
        let mut at = node;
        loop {
            match self.said.get(&at) {
                Some(Fate::Moves(to)) => {
                    let names = below.iter().rev().map(|&node| self.tree.name(node));
                    let to = to.iter().map(String::as_str).chain(names);
                    return Fate::Moves(to.map(str::to_owned).collect());
                }
                Some(fate) => return fate.clone(),
                None if at == ROOT => return Fate::Stays,
                None => {}
            }
            below.push(at);
            at = self.tree.parent(at);
        }
    }

    /// The names on the way to `node`.
    fn way(&self, mut node: NodeId) -> Vec<&'a str> {
        let mut way = Vec::new();
        while node != ROOT {
            way.push(self.tree.name(node));
            node = self.tree.parent(node);
        }
        way.reverse();
        way
    }

    /// Whether `node` is what only macOS has of another item. What the Finder remembers of a window is
    /// of no use to anyone and is not meant.
    fn is_unseen(&self, node: NodeId) -> bool {
        let folder = self.tree.parent(node);
        let beside = |name: &str| self.tree.child(folder, name).is_some();
        let is_double = !self.tree.is_dir(node) && is_double(self.tree.name(node), beside);
        is_double || self.way(node).first() == Some(&MAC)
    }

    /// What becomes of `node` when it is what only macOS has of another item, which nobody sees:
    /// it goes where that one goes.
    fn with_its_item(&self, node: NodeId) -> Fate {
        let way = self.way(node);
        let apart = way.first() == Some(&MAC);
        let mut names = way[usize::from(apart)..].to_vec();
        let double = names.last().and_then(|name| name.strip_prefix(DOUBLE));
        if let (Some(name), Some(last)) = (double, names.last_mut()) {
            *last = name;
        }
        if names.is_empty() || (!apart && double.is_none()) {
            return Fate::Stays;
        }
        // The item, or the folder it would be in.
        let mut found = ROOT;
        let mut left = &names[..];
        while let Some((name, rest)) = left.split_first()
            && let Some(child) = self.tree.child(found, name)
        {
            found = child;
            left = rest;
        }
        let mut to = match self.fate(found) {
            Fate::Moves(to) => to,
            fate => return fate,
        };
        to.extend(left.iter().map(|&name| name.to_owned()));
        if let (Some(_), Some(last)) = (double, to.last_mut()) {
            last.insert_str(0, DOUBLE);
        }
        if apart {
            to.insert(0, MAC.to_owned());
        }
        Fate::Moves(to)
    }

    /// The folders that no item names, that stay, and that nothing the user sees is in any more.
    fn bare(&self, nodes: &[Option<NodeId>], fates: &[Fate], hides: bool) -> Vec<Vec<String>> {
        let owned = |way: Vec<&str>| way.into_iter().map(str::to_owned).collect::<Vec<_>>();
        // Only what something was taken out of can be one.
        let mut bare = HashMap::new();
        for &node in self.said.keys() {
            let mut above = self.tree.parent(node);
            while above != ROOT {
                let named = self.tree.item(above).is_some();
                match self.fate(above) {
                    Fate::Stays if !named => bare.insert(owned(self.way(above)), true),
                    Fate::Moves(to) if !named => bare.insert(to, true),
                    _ => None,
                };
                above = self.tree.parent(above);
            }
        }
        if bare.is_empty() {
            return Vec::new();
        }
        for (node, fate) in nodes.iter().zip(fates) {
            let way = match (node, fate) {
                (Some(node), Fate::Stays) => owned(self.way(*node)),
                (_, Fate::Moves(to)) => to.clone(),
                _ => continue,
            };
            if hides && is_mac_file(&way) {
                continue;
            }
            for len in 1..=way.len() {
                if let Some(bare) = bare.get_mut(&way[..len]) {
                    *bare = false;
                }
            }
        }
        let mut bare: Vec<_> = bare
            .into_iter()
            .filter_map(|(way, bare)| bare.then_some(way))
            .collect();
        bare.sort();
        bare
    }
}
