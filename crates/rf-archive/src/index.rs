//! What is in an archive: the items as it lists them, and the folder tree they make.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::sync::Arc;
use std::time::SystemTime;

use hashbrown::HashTable;
use rf_core::{ArchiveProblem, Attributes, Entry, EntryKind, Os};
use rf_vfs::CancelToken;

use crate::names::{NameEncoding, Rules, path_in};

/// How many items a list can have. A list that has more is a trick, or no use in a window.
pub(crate) const MAX_ITEMS: usize = 2_000_000;
/// How many bytes a list can take for its names, for where its links lead, and for what else its
/// items say of themselves.
const MAX_BYTES: usize = 256 << 20;
/// The longest target of a link.
pub(crate) const MAX_LINK: usize = 32 << 10;
/// How many files and folders a tree can have: a folder no item names counts as well.
const MAX_NODES: usize = 4_000_000;

/// The name of an item as the archive keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RawName {
    /// In an encoding the archive does not name.
    Bytes(Box<[u8]>),
    Text(Box<str>),
}

impl RawName {
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self {
            RawName::Bytes(bytes) => bytes,
            RawName::Text(text) => text.as_bytes(),
        }
    }
}

/// One item as an archive lists it. Its place in the list is what a [`Backend`](crate::stream::Backend)
/// opens it by.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub(crate) name: RawName,
    /// Whether `\` parts folders in the name: a program of Windows wrote it.
    pub(crate) backslash: bool,
    pub(crate) kind: EntryKind,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) created: Option<SystemTime>,
    pub(crate) accessed: Option<SystemTime>,
    pub(crate) attributes: Attributes,
    /// Who may read, write and run it: `rwxrwxrwx` of Unix.
    pub(crate) mode: Option<u16>,
    /// Where a link leads, when the list says it and not the bytes of the item.
    pub(crate) link: Option<Arc<RawName>>,
}

impl Item {
    pub(crate) fn new(name: RawName, kind: EntryKind) -> Item {
        Item {
            name,
            backslash: false,
            kind,
            size: 0,
            modified: None,
            created: None,
            accessed: None,
            attributes: Attributes::empty(),
            mode: None,
            link: None,
        }
    }

    /// The names on the way to it, as the archive has them, without what leads nowhere: `./a` is
    /// `a`.
    fn way(&self) -> impl Iterator<Item = &[u8]> {
        let backslash = self.backslash;
        self.name
            .as_bytes()
            .split(move |&byte| byte == b'/' || (backslash && byte == b'\\'))
            .filter(|name| !name.is_empty() && *name != b".")
    }

    /// Gives the item what the attributes of DOS and Windows in `bits` say of it.
    pub(crate) fn set_dos_attributes(&mut self, bits: u32) {
        for (bit, attribute) in [
            (0x01, Attributes::READONLY),
            (0x02, Attributes::HIDDEN),
            (0x04, Attributes::SYSTEM),
            (0x20, Attributes::ARCHIVE),
        ] {
            self.attributes.set(attribute, bits & bit != 0);
        }
    }

    /// Gives the item what the mode of a Unix system says of it.
    pub(crate) fn set_unix_mode(&mut self, mode: Option<u32>) {
        let bits = mode.map_or(0, |mode| mode & 0o777);
        // Without any it says nothing: nobody could read it.
        self.mode = u16::try_from(bits).ok().filter(|&bits| bits != 0);
        if self.kind != EntryKind::File {
            return;
        }
        // What a new file has on Windows; Unix knows no such bit.
        self.attributes |= Attributes::ARCHIVE;
        if mode.is_some_and(|mode| mode != 0 && mode & 0o222 == 0) {
            self.attributes |= Attributes::READONLY;
        }
    }
}

/// The items of an archive, as they are read one after the other.
#[derive(Debug, Default)]
pub(crate) struct Items {
    list: Vec<Item>,
    bytes: usize,
    /// The items that are second names of others, by their place, and what each calls that one.
    second: BTreeMap<usize, RawName>,
}

impl Items {
    /// Adds the next item. Fails when the list has more than any archive a person made.
    pub(crate) fn push(&mut self, item: Item) -> Result<(), ArchiveProblem> {
        let link = item.link.as_ref().map_or(0, |link| link.as_bytes().len());
        if self.list.len() >= MAX_ITEMS || link > MAX_LINK {
            return Err(ArchiveProblem::Swells);
        }
        self.count(item.name.as_bytes().len() + link)?;
        self.list.push(item);
        Ok(())
    }

    /// Adds the next item, which is a second name of the one in front of it that is called `first`:
    /// see [`second_names`](Self::second_names).
    pub(crate) fn push_second(&mut self, item: Item, first: RawName) -> Result<(), ArchiveProblem> {
        self.count(first.as_bytes().len())?;
        self.second.insert(self.list.len(), first);
        self.push(item)
    }

    /// Notes that something of the list takes `bytes` more.
    pub(crate) fn count(&mut self, bytes: usize) -> Result<(), ArchiveProblem> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_BYTES {
            return Err(ArchiveProblem::Swells);
        }
        Ok(())
    }

    pub(crate) fn as_slice(&self) -> &[Item] {
        &self.list
    }

    /// The item `at`, which must be there.
    pub(crate) fn get_mut(&mut self, at: usize) -> &mut Item {
        &mut self.list[at]
    }

    /// Finds for each second name the item it is one of, which it gives, and makes it one: with its
    /// size, and as a link when that is one. Called once the list is whole.
    pub(crate) fn second_names(&mut self) -> HashMap<usize, usize> {
        fn plain(name: &RawName) -> &[u8] {
            let mut name = name.as_bytes();
            while let Some(rest) = name.strip_prefix(b"./") {
                name = rest;
            }
            name
        }
        let mut same = HashMap::new();
        let links = std::mem::take(&mut self.second);
        if links.is_empty() {
            return same;
        }
        // Of two items with one name the last one in front of the link is meant.
        let mut named: HashMap<&[u8], usize> = HashMap::new();
        for (at, item) in self.as_slice().iter().enumerate() {
            let target = links.get(&at).and_then(|link| named.get(plain(link)));
            let first = target.map_or(at, |target| *same.get(target).unwrap_or(target));
            if first != at {
                same.insert(at, first);
            }
            named.insert(plain(&item.name), at);
        }
        // From the front: the first of the names may be of nothing itself.
        for &at in links.keys() {
            let first = same.get(&at).map(|&first| self.as_slice()[first].clone());
            let item = self.get_mut(at);
            match first {
                Some(first) => {
                    item.kind = first.kind;
                    item.size = first.size;
                    item.link = first.link;
                }
                // Of nothing that is in here: there are no bytes to give.
                None => item.kind = EntryKind::Other,
            }
        }
        same
    }

    /// What the names that are bytes are most likely in.
    pub(crate) fn encoding(&self) -> NameEncoding {
        NameEncoding::guess(self.list.iter().filter_map(|item| match &item.name {
            RawName::Bytes(bytes) => Some(&**bytes),
            RawName::Text(_) => None,
        }))
    }
}

/// How a tree is made of the items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) os: Os,
    /// Not [`NameEncoding::Auto`].
    pub(crate) encoding: NameEncoding,
    pub(crate) hide_mac_files: bool,
    pub(crate) compose: bool,
}

/// No item: the root, and a folder that is only in the names of what is in it.
const NO_ITEM: u32 = u32::MAX;

#[derive(Debug)]
struct Node {
    name: Box<str>,
    parent: u32,
    item: u32,
    dir: bool,
    /// In the order the archive first names them.
    children: Vec<u32>,
}

/// The items of an archive as folders and files, each under one name.
///
/// - A folder is there when anything in it is, whether or not the archive lists it.
/// - Of two files the archive gives one name the last one counts, as when they are unpacked one
///   after the other.
/// - When a name is a file's and a folder's, the file's gets a `_`, so that both are there. So does
///   the name of a file that only here is the one of another: in letters of its own, with bytes
///   that mean nothing in the encoding, with a character no name can have.
#[derive(Debug)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    by_name: HashTable<u32>,
    hasher: RandomState,
}

/// A node of a [`Tree`].
pub(crate) type NodeId = u32;

pub(crate) const ROOT: NodeId = 0;

impl Tree {
    pub(crate) fn of(items: &[Item], shape: Shape, cancel: &CancelToken) -> io::Result<Tree> {
        Tree::with_nodes(items, shape, cancel).map(|(tree, _)| tree)
    }

    /// The tree, and the node of each item: `None` for one that is not shown, or is the root. Items
    /// of one name have one node.
    pub(crate) fn with_nodes(
        items: &[Item],
        shape: Shape,
        cancel: &CancelToken,
    ) -> io::Result<(Tree, Vec<Option<NodeId>>)> {
        let mut growing = Growing::new(items);
        let mut nodes = vec![None; items.len()];
        for (at, item) in items.iter().enumerate() {
            if at.is_multiple_of(1024) && cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let text = match &item.name {
                RawName::Bytes(bytes) => shape.encoding.read(bytes),
                RawName::Text(text) => text.to_string(),
            };
            let mut path = path_in(
                &text,
                Rules {
                    os: shape.os,
                    backslash: item.backslash,
                    compose: shape.compose,
                },
            );
            if shape.hide_mac_files && is_mac_file(&path) {
                continue;
            }
            let dir = item.kind == EntryKind::Dir;
            let name = match path.pop() {
                Some(name) => name,
                // The root itself.
                None if dir => continue,
                None => "_".to_owned(),
            };
            let mut folder = ROOT;
            for part in path {
                folder = growing.folder(folder, part)?;
            }
            let node = if dir {
                growing.folder(folder, name)?
            } else {
                growing.file(folder, name, item)?
            };
            growing.tree.nodes[at_index(node)].item = u32::try_from(at).unwrap_or(NO_ITEM);
            nodes[at] = Some(node);
        }
        let mut tree = growing.tree;
        if shape.hide_mac_files {
            tree.hide_doubles();
        }
        Ok((tree, nodes))
    }

    /// Leaves out `._name` next to `name`: a tar of macOS keeps there what only macOS has of an
    /// item.
    fn hide_doubles(&mut self) {
        let is_double = |&node: &NodeId| {
            let Node {
                name, parent, dir, ..
            } = &self.nodes[at_index(node)];
            !dir && is_double(name, |name| self.child(*parent, name).is_some())
        };
        let len = u32::try_from(self.nodes.len()).unwrap_or(NO_ITEM);
        let doubles: HashSet<NodeId> = (1..len).filter(is_double).collect();
        let parents: HashSet<NodeId> = doubles.iter().map(|&node| self.parent(node)).collect();
        for &node in &doubles {
            self.forget_name(node);
        }
        for parent in parents {
            let children = &mut self.nodes[at_index(parent)].children;
            children.retain(|child| !doubles.contains(child));
        }
    }

    fn hash(&self, parent: NodeId, name: &str) -> u64 {
        self.hasher.hash_one((parent, name))
    }

    /// The child of `parent` with this name.
    pub(crate) fn child(&self, parent: NodeId, name: &str) -> Option<NodeId> {
        self.by_name
            .find(self.hash(parent, name), |&node| {
                let node = &self.nodes[at_index(node)];
                node.parent == parent && *node.name == *name
            })
            .copied()
    }

    /// The node at `path` from the root.
    pub(crate) fn find<'a>(&self, path: impl IntoIterator<Item = &'a str>) -> Option<NodeId> {
        path.into_iter()
            .try_fold(ROOT, |node, name| self.child(node, name))
    }

    fn rename(&mut self, node: NodeId, name: String) {
        self.forget_name(node);
        self.nodes[at_index(node)].name = name.into();
        self.put(node);
    }

    /// Makes `node` impossible to find by its name.
    fn forget_name(&mut self, node: NodeId) {
        let Node { name, parent, .. } = &self.nodes[at_index(node)];
        let hash = self.hash(*parent, name);
        if let Ok(entry) = self.by_name.find_entry(hash, |&other| other == node) {
            entry.remove();
        }
    }

    fn add(&mut self, parent: NodeId, name: String, dir: bool) -> Result<NodeId, ArchiveProblem> {
        if self.nodes.len() >= MAX_NODES {
            return Err(ArchiveProblem::Swells);
        }
        let node = u32::try_from(self.nodes.len()).map_err(|_| ArchiveProblem::Swells)?;
        self.nodes.push(Node {
            name: name.into(),
            parent,
            item: NO_ITEM,
            dir,
            children: Vec::new(),
        });
        self.nodes[at_index(parent)].children.push(node);
        self.put(node);
        Ok(node)
    }

    /// Makes `node` findable by its name.
    fn put(&mut self, node: NodeId) {
        let Tree {
            nodes,
            by_name,
            hasher,
        } = self;
        let hash_of = |&node: &NodeId| {
            let node = &nodes[at_index(node)];
            hasher.hash_one((node.parent, &*node.name))
        };
        by_name.insert_unique(hash_of(&node), node, hash_of);
    }

    pub(crate) fn name(&self, node: NodeId) -> &str {
        &self.nodes[at_index(node)].name
    }

    pub(crate) fn is_dir(&self, node: NodeId) -> bool {
        self.nodes[at_index(node)].dir
    }

    pub(crate) fn parent(&self, node: NodeId) -> NodeId {
        self.nodes[at_index(node)].parent
    }

    pub(crate) fn children(&self, node: NodeId) -> &[NodeId] {
        &self.nodes[at_index(node)].children
    }

    /// Where the item of `node` is in the list; `None` for a folder the list does not name.
    pub(crate) fn item(&self, node: NodeId) -> Option<usize> {
        let item = self.nodes[at_index(node)].item;
        (item != NO_ITEM).then(|| at_index(item))
    }

    /// What a listing shows of `node`.
    pub(crate) fn entry(&self, node: NodeId, items: &[Item], os: Os) -> Entry {
        let Node { name, dir, .. } = &self.nodes[at_index(node)];
        let item = self.item(node).and_then(|at| items.get(at));
        let kind = match item {
            _ if *dir => EntryKind::Dir,
            Some(item) => item.kind,
            None => EntryKind::Other,
        };
        let mut entry = Entry::new(&**name, kind);
        if let Some(item) = item {
            entry.size = if *dir { 0 } else { item.size };
            entry.modified = item.modified;
            entry.created = item.created;
            entry.accessed = item.accessed;
            entry.attributes = item.attributes;
        }
        // What a disk says of a dot file there.
        if os != Os::Windows && name.starts_with('.') {
            entry.attributes |= Attributes::HIDDEN;
        }
        entry
    }
}

/// A [`Tree`] that gets its items one after the other.
struct Growing<'a> {
    tree: Tree,
    items: &'a [Item],
    /// The files that have another name than their own, by what the archive calls them.
    moved: HashMap<Vec<u8>, NodeId>,
    /// How many other names were tried for a name that was taken.
    tried: HashMap<(NodeId, String), u32>,
}

impl<'a> Growing<'a> {
    fn new(items: &'a [Item]) -> Growing<'a> {
        let mut tree = Tree {
            nodes: Vec::with_capacity(items.len() + 1),
            by_name: HashTable::with_capacity(items.len()),
            hasher: RandomState::new(),
        };
        tree.nodes.push(Node {
            name: "".into(),
            parent: ROOT,
            item: NO_ITEM,
            dir: true,
            children: Vec::new(),
        });
        Growing {
            tree,
            items,
            moved: HashMap::new(),
            tried: HashMap::new(),
        }
    }

    /// The folder `name` in `parent`, made when it is not there.
    fn folder(&mut self, parent: NodeId, name: String) -> Result<NodeId, ArchiveProblem> {
        match self.tree.child(parent, &name) {
            Some(node) if self.tree.is_dir(node) => return Ok(node),
            Some(file) => {
                let free = self.free_name(parent, &name);
                self.tree.rename(file, free);
                if let Some(item) = self.tree.item(file) {
                    self.moved.insert(called(&self.items[item]), file);
                }
            }
            None => {}
        }
        self.tree.add(parent, name, true)
    }

    /// The file `name` in `parent` that `item` is, made when it is not there.
    fn file(
        &mut self,
        parent: NodeId,
        name: String,
        item: &Item,
    ) -> Result<NodeId, ArchiveProblem> {
        let Some(there) = self.tree.child(parent, &name) else {
            return self.tree.add(parent, name, false);
        };
        if !self.tree.is_dir(there)
            && let Some(before) = self.tree.item(there)
            && self.items[before].way().eq(item.way())
        {
            return Ok(there);
        }
        let called = called(item);
        if let Some(&node) = self.moved.get(&called) {
            return Ok(node);
        }
        let free = self.free_name(parent, &name);
        let node = self.tree.add(parent, free, false)?;
        self.moved.insert(called, node);
        Ok(node)
    }

    /// `name` with a `_` in front of its ending, and with a number after that when need be, so that
    /// nothing in `parent` has it.
    fn free_name(&mut self, parent: NodeId, name: &str) -> String {
        let end = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
        let (stem, ending) = name.split_at(end);
        // Goes on where the last search ended: a list can have thousands of one name.
        let tried = self.tried.entry((parent, name.to_owned())).or_insert(0);
        loop {
            *tried += 1;
            let free = match *tried {
                1 => format!("{stem}_{ending}"),
                number => format!("{stem}_{number}{ending}"),
            };
            if self.tree.child(parent, &free).is_none() {
                return free;
            }
        }
    }
}

/// What the archive calls `item`, whole.
fn called(item: &Item) -> Vec<u8> {
    item.way().collect::<Vec<_>>().join(&b'/')
}

fn at_index(id: u32) -> usize {
    usize::try_from(id).unwrap_or(usize::MAX)
}

/// Whether `name` is what a tar of macOS calls that which only macOS has of an item: `._name` next to
/// `name`, `beside` telling what else is in the folder.
pub(crate) fn is_double(name: &str, beside: impl Fn(&str) -> bool) -> bool {
    name.strip_prefix("._").is_some_and(beside)
}

/// Whether macOS put this in an archive for itself: the folder of resource forks its zips have,
/// and what the Finder remembers of a folder's window.
pub(crate) fn is_mac_file(path: &[String]) -> bool {
    path.first().is_some_and(|first| first == "__MACOSX")
        || path.last().is_some_and(|last| last == ".DS_Store")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPE: Shape = Shape {
        os: Os::Other,
        encoding: NameEncoding::Utf8,
        hide_mac_files: true,
        compose: false,
    };

    fn tree(names: &[&str], shape: Shape) -> Tree {
        let items: Vec<Item> = names
            .iter()
            .map(|name| {
                let kind = if name.ends_with('/') {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                };
                Item::new(RawName::Text((*name).into()), kind)
            })
            .collect();
        Tree::of(&items, shape, &CancelToken::new()).expect("a tree")
    }

    /// Every path of `tree`, a folder's with a `/`, and the item it is.
    fn paths(tree: &Tree) -> Vec<(String, Option<usize>)> {
        fn walk(tree: &Tree, node: NodeId, at: &str, out: &mut Vec<(String, Option<usize>)>) {
            for &child in tree.children(node) {
                let name = &tree.nodes[at_index(child)].name;
                let dir = tree.is_dir(child);
                let path = format!("{at}{name}{}", if dir { "/" } else { "" });
                assert_eq!(tree.child(node, name), Some(child), "{path}");
                assert_eq!(tree.parent(child), node);
                out.push((path.clone(), tree.item(child)));
                walk(tree, child, &path, out);
            }
        }
        let mut out = Vec::new();
        walk(tree, ROOT, "", &mut out);
        out
    }

    fn named(tree: &Tree) -> Vec<String> {
        paths(tree).into_iter().map(|(path, _)| path).collect()
    }

    #[test]
    fn folders_no_item_names_are_there() {
        let tree = tree(&["a/b/c.txt", "a/", "a/d.txt", "./", "/"], SHAPE);
        assert_eq!(
            paths(&tree),
            [
                ("a/".to_owned(), Some(1)),
                ("a/b/".to_owned(), None),
                ("a/b/c.txt".to_owned(), Some(0)),
                ("a/d.txt".to_owned(), Some(2)),
            ]
        );
        assert_eq!(tree.find(["a", "b", "x"]), None);
        assert_eq!(tree.find([]), Some(ROOT));
    }

    #[test]
    fn the_last_of_one_name_counts() {
        let tree = tree(&["a.txt", "b.txt", "a.txt"], SHAPE);
        assert_eq!(
            paths(&tree),
            [("a.txt".to_owned(), Some(2)), ("b.txt".to_owned(), Some(1))]
        );
    }

    #[test]
    fn a_file_and_a_folder_of_one_name_are_both_there() {
        assert_eq!(named(&tree(&["a", "a/b"], SHAPE)), ["a_", "a/", "a/b"]);
        assert_eq!(named(&tree(&["a/b", "a"], SHAPE)), ["a/", "a/b", "a_"]);
        assert_eq!(
            named(&tree(&["a_", "a", "a/b", "a/"], SHAPE)),
            ["a_", "a_2", "a/", "a/b"]
        );
    }

    #[test]
    fn what_macos_adds_is_left_out() {
        let names = ["a/x.txt", "a/.DS_Store", "__MACOSX/a/._x.txt", ".DS_Store"];
        assert_eq!(named(&tree(&names, SHAPE)), ["a/", "a/x.txt"]);
        let all = Shape {
            hide_mac_files: false,
            ..SHAPE
        };
        assert_eq!(named(&tree(&names, all)).len(), 7);
    }

    #[test]
    fn a_name_with_nothing_in_it_is_a_file_still() {
        assert_eq!(named(&tree(&["", "."], SHAPE)), ["_"]);
        assert_eq!(named(&tree(&["", ".."], SHAPE)), ["_", "__"]);
    }

    #[test]
    fn a_list_has_an_end() {
        let mut items = Items::default();
        let long: Box<str> = "x".repeat(65_000).into();
        let mut pushed = 0_usize;
        while items
            .push(Item::new(RawName::Text(long.clone()), EntryKind::File))
            .is_ok()
        {
            pushed += 1;
            assert!(pushed * 65_000 <= MAX_BYTES);
        }
    }
}
