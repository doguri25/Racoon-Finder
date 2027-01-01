//! The folders that were looked at, for a panel that comes back to one. They are for the eyes alone: what is
//! done to files asks the server.

use std::collections::HashMap;
use std::sync::Arc;

use rf_core::{Entry, VPath};

const MOST_FOLDERS: usize = 200;
const MOST_ENTRIES: usize = 200_000;

/// What a folder had in it.
#[derive(Clone, Debug)]
pub(crate) struct Folder {
    pub(crate) entries: Arc<[Entry]>,
    /// How many items have a name that leads out of the folder.
    pub(crate) left_out: usize,
}

#[derive(Debug, Default)]
pub(crate) struct Seen {
    folders: HashMap<VPath, (u64, Folder)>,
    entries: usize,
    /// Goes up with each use.
    time: u64,
    /// The lists that are being read.
    running: Vec<Running>,
}

#[derive(Debug)]
struct Running {
    number: u64,
    dir: VPath,
    /// Something in the folder was changed meanwhile.
    is_old: bool,
}

impl Seen {
    pub(crate) fn get(&mut self, dir: &VPath) -> Option<Folder> {
        self.time += 1;
        let (used, folder) = self.folders.get_mut(dir)?;
        *used = self.time;
        Some(folder.clone())
    }

    /// A list of `dir` is about to be read. The number is for [`ended`](Self::ended).
    pub(crate) fn begun(&mut self, dir: &VPath) -> u64 {
        self.time += 1;
        self.running.push(Running {
            number: self.time,
            dir: dir.clone(),
            is_old: false,
        });
        self.time
    }

    /// The list `number` has ended, with `folder` when all of it has come: else what was known of the folder
    /// stays, as of a server that is out of reach. A list during which the folder was changed may have the
    /// change or not, and is not kept.
    pub(crate) fn ended(&mut self, number: u64, folder: Option<Folder>) {
        let Some(at) = self.running.iter().position(|one| one.number == number) else {
            return;
        };
        let Running { dir, is_old, .. } = self.running.swap_remove(at);
        if let Some(folder) = folder.filter(|_| !is_old) {
            self.keep(dir, folder);
        }
    }

    fn keep(&mut self, dir: VPath, folder: Folder) {
        self.drop_folder(&dir);
        if folder.entries.len() > MOST_ENTRIES {
            return;
        }
        self.entries += folder.entries.len();
        self.time += 1;
        self.folders.insert(dir, (self.time, folder));
        while self.folders.len() > MOST_FOLDERS || self.entries > MOST_ENTRIES {
            let longest_ago = self.folders.iter().min_by_key(|(_, (used, _))| *used);
            let Some(dir) = longest_ago.map(|(dir, _)| dir.clone()) else {
                return;
            };
            self.drop_folder(&dir);
        }
    }

    fn drop_folder(&mut self, dir: &VPath) {
        if let Some((_, folder)) = self.folders.remove(dir) {
            self.entries -= folder.entries.len();
        }
    }

    /// Something happened to the item `path`: what its folder had in it is no more so, nor what was in it.
    pub(crate) fn changed(&mut self, path: &VPath) {
        let folder = path.parent();
        let is_hit = |dir: &VPath| Some(dir) == folder.as_ref() || dir.starts_with(path);
        for running in &mut self.running {
            running.is_old |= is_hit(&running.dir);
        }
        let old: Vec<VPath> = self
            .folders
            .keys()
            .filter(|dir| is_hit(dir))
            .cloned()
            .collect();
        for dir in old {
            self.drop_folder(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use rf_core::EntryKind;

    use super::*;

    fn at(path: &str) -> VPath {
        VPath::parse(&format!("remote://0123456789abcdef{path}")).unwrap()
    }

    fn folder(entries: usize) -> Folder {
        let entry = |number: usize| Entry::new(number.to_string(), EntryKind::File);
        Folder {
            entries: (0..entries).map(entry).collect(),
            left_out: 0,
        }
    }

    fn look(seen: &mut Seen, dir: &str, entries: usize) {
        let number = seen.begun(&at(dir));
        seen.ended(number, Some(folder(entries)));
    }

    #[test]
    fn what_was_looked_at_last_is_kept() {
        let mut seen = Seen::default();
        for number in 0..MOST_FOLDERS {
            look(&mut seen, &format!("/{number}"), 1);
        }
        assert!(seen.get(&at("/0")).is_some());
        look(&mut seen, "/new", 1);
        // The first one was used since.
        assert!(seen.get(&at("/0")).is_some());
        assert!(seen.get(&at("/1")).is_none());
        assert!(seen.get(&at("/2")).is_some());

        look(&mut seen, "/large", MOST_ENTRIES - 1);
        assert_eq!(seen.folders.len(), 2);
        look(&mut seen, "/too large", MOST_ENTRIES + 1);
        assert!(seen.get(&at("/too large")).is_none());
        assert!(seen.get(&at("/large")).is_some());
    }

    #[test]
    fn a_change_forgets_what_it_touched() {
        let mut seen = Seen::default();
        for dir in ["", "/a", "/a/b", "/a/b/c", "/ab"] {
            look(&mut seen, dir, 3);
        }
        seen.changed(&at("/a/b"));
        for (dir, stays) in [
            ("", true),
            ("/a", false),
            ("/a/b", false),
            ("/a/b/c", false),
            ("/ab", true),
        ] {
            assert_eq!(seen.get(&at(dir)).is_some(), stays, "{dir}");
        }
        assert_eq!(seen.entries, 6);
    }

    #[test]
    fn a_list_that_was_read_during_a_change_is_not_kept() {
        let mut seen = Seen::default();
        look(&mut seen, "/a", 1);
        let (one, two) = (seen.begun(&at("/a")), seen.begun(&at("/b")));
        seen.changed(&at("/a/new"));
        seen.ended(one, Some(folder(2)));
        seen.ended(two, Some(folder(2)));
        assert!(seen.get(&at("/a")).is_none());
        assert!(seen.get(&at("/b")).is_some());
        // One that broke off says nothing.
        let number = seen.begun(&at("/b"));
        seen.ended(number, None);
        assert!(seen.get(&at("/b")).is_some());
        assert!(seen.running.is_empty());
    }
}
