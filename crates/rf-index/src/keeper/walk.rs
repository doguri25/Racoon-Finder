//! A walk through all folders of a place ([`Walk`]): which one is read next.
//!
//! What is near to the user comes first, one folder after the other, each with all that is in it. To get
//! there the folders on the way are read. Then comes the rest, from the top down. Each folder is read once.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use crate::store::{ItemId, NONE, Store};

/// Which items something holds for, a bit for each.
#[derive(Debug, Default)]
pub(super) struct Bits(Vec<u64>);

impl Bits {
    pub(super) fn has(&self, id: ItemId) -> bool {
        let at = id.0 as usize;
        self.0
            .get(at / 64)
            .is_some_and(|bits| bits >> (at % 64) & 1 == 1)
    }

    fn set(&mut self, id: ItemId, is: bool) {
        let at = id.0 as usize;
        if self.0.len() <= at / 64 {
            self.0.resize(at / 64 + 1, 0);
        }
        let bit = 1 << (at % 64);
        if is {
            self.0[at / 64] |= bit;
        } else {
            self.0[at / 64] &= !bit;
        }
    }

    /// The same for the numbers that the items have now.
    fn renumbered(&self, numbers: &[u32]) -> Bits {
        let mut bits = Bits::default();
        for (old, new) in (0..).zip(numbers) {
            if *new != NONE && self.has(ItemId(old)) {
                bits.set(ItemId(*new), true);
            }
        }
        bits
    }
}

/// The items that have another id by now, as they have another name.
pub(super) type Moved = HashMap<ItemId, ItemId>;

pub(super) fn id_now(moved: &Moved, mut id: ItemId) -> ItemId {
    while let Some(now) = moved.get(&id) {
        id = *now;
    }
    id
}

/// The number that an item has in the store that was packed.
pub(super) fn renumbered(numbers: &[u32], moved: &Moved, id: ItemId) -> Option<ItemId> {
    let now = id_now(moved, id).0;
    let number = *numbers.get(now as usize)?;
    (number != NONE).then_some(ItemId(number))
}

/// What a folder is read for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// It leads to one that is near.
    Way,
    Near,
    Rest,
}

/// What comes next of a walk.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Next {
    Read(ItemId, Part),
    /// What comes next is known when a folder that is being read has been read.
    Wait,
    Nothing,
}

/// Why all is walked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// It was never done, or it is time.
    Time,
    /// Changes were lost.
    Loss,
    /// The user wants it.
    Hand,
}

#[derive(Debug)]
pub(super) struct Walk {
    /// The near folders that were not begun yet.
    first: VecDeque<PathBuf>,
    near: VecDeque<ItemId>,
    rest: VecDeque<ItemId>,
    /// Which folders were asked for, and which were answered.
    asked: Bits,
    read: Bits,
    /// How many are being read now, and how many of them are near or on the way.
    out: usize,
    out_near: usize,
    pub(super) cause: Cause,
    /// Whether no change was lost since it began: once it is through, all is known.
    pub(super) is_sound: bool,
    /// It is through, and it is looked whether the place is still there.
    pub(super) is_closing: bool,
}

impl Walk {
    pub(super) fn new(root: ItemId, first: &[PathBuf], cause: Cause) -> Walk {
        Walk {
            first: first.iter().cloned().collect(),
            near: VecDeque::new(),
            rest: VecDeque::from([root]),
            asked: Bits::default(),
            read: Bits::default(),
            out: 0,
            out_near: 0,
            cause,
            is_sound: true,
            is_closing: false,
        }
    }

    pub(super) fn is_through(&self) -> bool {
        self.out == 0 && self.first.is_empty() && self.near.is_empty() && self.rest.is_empty()
    }

    /// Whether it has come by that folder: what is in it is known, and will be read.
    pub(super) fn has_read(&self, folder: ItemId) -> bool {
        self.read.has(folder)
    }

    /// Whether that folder was read or is being read. If not, it will be, with all that is in it then.
    pub(super) fn has_asked(&self, folder: ItemId) -> bool {
        self.asked.has(folder)
    }

    /// The folder was read by somebody else, who goes on with what is in it.
    pub(super) fn leave(&mut self, folder: ItemId) {
        self.asked.set(folder, true);
        self.read.set(folder, true);
    }

    /// The folder has another id from now on.
    pub(super) fn rename(&mut self, from: ItemId, to: ItemId) {
        self.asked.set(to, self.asked.has(from));
        self.read.set(to, self.read.has(from));
    }

    /// The next folder that is near to the user. `enters` tells of a folder on the way whether what is in
    /// it is searched.
    pub(super) fn next_near(
        &mut self,
        store: &Store,
        moved: &Moved,
        enters: impl Fn(ItemId) -> bool,
    ) -> Next {
        loop {
            while let Some(id) = self.near.pop_front() {
                if let Some(id) = self.take(store, id_now(moved, id)) {
                    self.out_near += 1;
                    return Next::Read(id, Part::Near);
                }
            }
            if self.out_near > 0 {
                return Next::Wait;
            }
            let Some(path) = self.first.front() else {
                return Next::Nothing;
            };
            let at = store.nearest(path);
            let is_it = store.find(path) == Some(at);
            if !enters(at) {
                self.first.pop_front();
                continue;
            }
            if self.read.has(at) {
                // It is not there, or it was read on the way to another, and what is in it was not.
                if is_it {
                    let folders = store.folders_in(at).into_iter().map(|(id, _)| id);
                    self.near.extend(folders.filter(|id| enters(*id)));
                }
                self.first.pop_front();
                continue;
            }
            if is_it {
                self.first.pop_front();
            }
            let Some(id) = self.take(store, at) else {
                // It is being read for the rest of the walk.
                return Next::Wait;
            };
            self.out_near += 1;
            return Next::Read(id, if is_it { Part::Near } else { Part::Way });
        }
    }

    pub(super) fn next_of_rest(&mut self, store: &Store, moved: &Moved) -> Next {
        while let Some(id) = self.rest.pop_front() {
            if let Some(id) = self.take(store, id_now(moved, id)) {
                return Next::Read(id, Part::Rest);
            }
        }
        if self.out > 0 {
            Next::Wait
        } else {
            Next::Nothing
        }
    }

    /// Notes that the folder is being read. `None` if it was already, or is gone.
    fn take(&mut self, store: &Store, id: ItemId) -> Option<ItemId> {
        if self.asked.has(id) || !store.has(id) {
            return None;
        }
        self.asked.set(id, true);
        self.out += 1;
        Some(id)
    }

    /// The folder was read, and these are the folders in it. If it could not be, or is gone, there are none.
    pub(super) fn answered(&mut self, folder: ItemId, part: Part, folders: Vec<ItemId>) {
        self.come_back(part);
        self.read.set(folder, true);
        match part {
            Part::Near => self.near.extend(folders),
            Part::Way | Part::Rest => self.rest.extend(folders),
        }
    }

    /// The folder has another name since it was asked for, and is to be read by that.
    pub(super) fn ask_again(&mut self, folder: ItemId, part: Part) {
        self.come_back(part);
        self.asked.set(folder, false);
        match part {
            Part::Near => self.near.push_front(folder),
            Part::Way | Part::Rest => self.rest.push_front(folder),
        }
    }

    /// The answer about a folder has come, and nothing is to be done with it: the folder is gone.
    pub(super) fn come_back(&mut self, part: Part) {
        self.out = self.out.saturating_sub(1);
        if part != Part::Rest {
            self.out_near = self.out_near.saturating_sub(1);
        }
    }

    /// The store was packed.
    pub(super) fn renumber(&mut self, numbers: &[u32], moved: &Moved) {
        for queue in [&mut self.near, &mut self.rest] {
            let ids = std::mem::take(queue).into_iter();
            *queue = ids
                .filter_map(|id| renumbered(numbers, moved, id))
                .collect();
        }
        self.asked = self.asked.renumbered(numbers);
        self.read = self.read.renumbered(numbers);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::store::{Item, ItemKind};

    fn folder(name: &str) -> Item {
        Item {
            name: name.into(),
            kind: ItemKind::Folder,
            size: 0,
            modified: None,
            created: None,
            hidden: false,
            away: false,
        }
    }

    /// `a/b`, `a/c`, and `z`.
    fn store() -> Store {
        let mut store = Store::new(top());
        let root = store.root_id();
        let a = store.put(root, folder("a")).unwrap();
        for name in ["b", "c"] {
            store.put(a, folder(name)).unwrap();
        }
        store.put(root, folder("z")).unwrap();
        store
    }

    fn top() -> PathBuf {
        PathBuf::from(if cfg!(windows) { r"T:\top" } else { "/top" })
    }

    /// What is read, in its order, if each folder is answered at once.
    fn order(store: &Store, mut walk: Walk) -> Vec<(String, Part)> {
        let moved = Moved::new();
        let mut order = Vec::new();
        loop {
            let next = match walk.next_near(store, &moved, |_| true) {
                Next::Nothing => walk.next_of_rest(store, &moved),
                next => next,
            };
            let Next::Read(id, part) = next else {
                assert_eq!(next, Next::Nothing);
                assert!(walk.is_through());
                return order;
            };
            let path = store.path_of(id);
            let way = path.strip_prefix(top()).unwrap();
            order.push((way.display().to_string().replace('\\', "/"), part));
            let folders = store.folders_in(id).into_iter().map(|(id, _)| id);
            walk.answered(id, part, folders.collect());
        }
    }

    #[test]
    fn what_is_near_comes_first_and_each_folder_once() {
        let store = store();
        let near = [top().join("a").join("c"), top().join("a"), top().join("no")];
        let walk = Walk::new(store.root_id(), &near, Cause::Time);
        let order = order(&store, walk);
        let parts: Vec<(&str, Part)> = order.iter().map(|(way, part)| (&**way, *part)).collect();
        // The folders of this store are known from the start: nothing has to be read on the way.
        assert_eq!(
            parts,
            [
                ("a/c", Part::Near),
                ("a", Part::Near),
                ("a/b", Part::Near),
                ("", Part::Way),
                ("z", Part::Rest),
            ]
        );
    }

    #[test]
    fn a_folder_that_is_packed_or_has_another_name_is_still_to_be_read() {
        let mut store = store();
        let find = |store: &Store, names: &str| store.find(&top().join(names)).unwrap();
        let (a, z) = (find(&store, "a"), find(&store, "z"));
        let mut walk = Walk::new(store.root_id(), &[], Cause::Time);
        let moved = Moved::new();
        assert_eq!(
            walk.next_of_rest(&store, &moved),
            Next::Read(store.root_id(), Part::Rest)
        );
        assert_eq!(walk.next_of_rest(&store, &moved), Next::Wait);
        walk.answered(store.root_id(), Part::Rest, vec![a, z]);

        let named = store.rename(z, store.root_id(), "y".as_ref()).unwrap();
        let moved = Moved::from([(z, named)]);
        store.remove(a);
        let (store, numbers) = store.packed_anew();
        walk.renumber(&numbers, &moved);
        let y = find(&store, "y");
        assert_eq!(
            walk.next_of_rest(&store, &Moved::new()),
            Next::Read(y, Part::Rest)
        );
        assert!(!walk.has_read(y) && walk.has_read(store.root_id()));
        walk.ask_again(y, Part::Rest);
        assert_eq!(
            walk.next_of_rest(&store, &Moved::new()),
            Next::Read(y, Part::Rest)
        );
        walk.answered(y, Part::Rest, Vec::new());
        assert!(walk.is_through());
        assert_eq!(Path::new("y").file_name(), store.path_of(y).file_name());
    }
}
