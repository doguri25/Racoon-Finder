//! The disks that are being ejected (MACX-04), kept once for the app: every window reads the one list,
//! so that a window that opens later, or whose folders are still looked for, knows them too. Each disk
//! ends with its own answer, whatever the others do.
//!
//! What waits to be written to a slow disk is written before the disk has gone, and it must not be
//! unplugged until then. A note of its own says so of each disk, in every window ([`Ejects::notes`]).

use std::cell::RefCell;
use std::rc::Rc;

use rf_core::VPath;

use super::is_on;
use crate::words;

/// A disk that was asked for.
#[derive(Debug)]
struct Disk {
    id: u64,
    name: String,
    /// The top folders of its volumes, by which it is known when it is asked for again.
    roots: Vec<VPath>,
    /// It was answered, and nobody could say whether all is written to it. It is not on its way then:
    /// it can be asked for again, and used.
    unsure: bool,
    /// Its note shows.
    noted: bool,
}

/// What came of a disk that was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It has gone, and all is written to it.
    Went,
    /// It is as it was.
    Stays,
    /// Nobody could say whether all is written to it: the system may still be at it.
    Unsure,
}

/// The disks that are being ejected, and those that may still be written to. Clones share the list.
#[derive(Clone, Debug, Default)]
pub struct Ejects(Rc<RefCell<List>>);

#[derive(Debug, Default)]
struct List {
    last: u64,
    disks: Vec<Disk>,
}

impl List {
    fn disk(&mut self, id: u64) -> Option<&mut Disk> {
        self.disks.iter_mut().find(|disk| disk.id == id)
    }
}

impl Ejects {
    /// The disk `name` with the volumes at `roots` goes from now on, under the number returned. `None`
    /// when one of them is on its way already: its note says so once more.
    pub fn begin(&self, roots: &[VPath], name: &str) -> Option<u64> {
        let mut list = self.0.borrow_mut();
        let mut goes = false;
        for disk in &mut list.disks {
            if !disk.unsure && roots.iter().any(|root| is_on(root, &disk.roots)) {
                disk.noted = true;
                goes = true;
            }
        }
        if goes {
            return None;
        }
        list.last += 1;
        let id = list.last;
        list.disks.push(Disk {
            id,
            name: name.to_owned(),
            roots: roots.to_vec(),
            unsure: false,
            noted: false,
        });
        Some(id)
    }

    /// The volumes at `more` go with the disk `id`, which shows as `name` now.
    pub fn goes_with(&self, id: u64, more: &[VPath], name: &str) {
        if let Some(disk) = self.0.borrow_mut().disk(id) {
            disk.roots.extend_from_slice(more);
            name.clone_into(&mut disk.name);
        }
    }

    /// The disk `id` has been asked for a while ago: a note says that it is on its way, if it still is.
    pub fn takes_long(&self, id: u64) {
        if let Some(disk) = self.0.borrow_mut().disk(id) {
            disk.noted = true;
        }
    }

    /// The disk `id` has been answered for. After [`Answer::Unsure`] its note says that the system may
    /// still be writing to it, until the user closes that or the same disk is answered for again: only
    /// a disk that stays leaves the warning as true as it was.
    pub fn end(&self, id: u64, answer: Answer) {
        let mut list = self.0.borrow_mut();
        let Some(ended) = list.disk(id) else { return };
        ended.unsure = answer == Answer::Unsure;
        ended.noted = ended.unsure;
        let roots = ended.roots.clone();
        list.disks.retain(|disk| {
            if disk.id == id {
                return disk.unsure;
            }
            let same = disk.roots.iter().any(|root| roots.contains(root));
            answer == Answer::Stays || !disk.unsure || !same
        });
    }

    /// The user closed the note of the disk `id`. A disk that still goes says so again when it is asked
    /// for once more.
    pub fn close_note(&self, id: u64) {
        let mut list = self.0.borrow_mut();
        list.disks.retain(|disk| disk.id != id || !disk.unsure);
        if let Some(disk) = list.disk(id) {
            disk.noted = false;
        }
    }

    /// The last disk that may still be written to: its note does not close by itself.
    pub fn newest_unsure(&self) -> Option<u64> {
        let list = self.0.borrow();
        let unsure = list.disks.iter().rev().find(|disk| disk.unsure);
        unsure.map(|disk| disk.id)
    }

    /// The notes that show, the first disk's first: the number of the disk, and what its note says in
    /// the language of the moment.
    pub fn notes(&self) -> Vec<(u64, String)> {
        let list = self.0.borrow();
        let noted = list.disks.iter().filter(|disk| disk.noted);
        noted
            .map(|disk| {
                let text = if disk.unsure {
                    words::eject_unfinished(&disk.name)
                } else {
                    words::eject_going(&disk.name)
                };
                (disk.id, text)
            })
            .collect()
    }

    /// The top folders of the volumes that are being ejected.
    pub fn roots(&self) -> Vec<VPath> {
        let list = self.0.borrow();
        let going = list.disks.iter().filter(|disk| !disk.unsure);
        going.flat_map(|disk| &disk.roots).cloned().collect()
    }

    /// Whether `path` is on a disk that is being ejected.
    pub fn has(&self, path: &VPath) -> bool {
        let list = self.0.borrow();
        let mut going = list.disks.iter().filter(|disk| !disk.unsure);
        going.any(|disk| is_on(path, &disk.roots))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    fn said(ejects: &Ejects) -> Vec<String> {
        ejects.notes().into_iter().map(|(_, text)| text).collect()
    }

    #[test]
    fn each_disk_ends_with_its_own_answer() {
        let ejects = Ejects::default();
        let windows = ejects.clone();
        let usb = ejects.begin(&[root("usb")], "USB").expect("it goes");
        let card = ejects.begin(&[root("card")], "카드").expect("it goes too");
        assert_eq!(windows.roots(), [root("usb"), root("card")]);
        assert_eq!(said(&windows), Vec::<String>::new(), "a moment later");
        ejects.takes_long(usb);
        ejects.takes_long(card);
        let (usb_goes, card_goes) = (words::eject_going("USB"), words::eject_going("카드"));
        assert_eq!(said(&windows), [usb_goes, card_goes.clone()]);

        ejects.end(usb, Answer::Went);
        assert!(!windows.has(&root("usb")) && windows.has(&root("card")));
        assert_eq!(said(&windows), [card_goes]);
        // It was answered before its note was due.
        ejects.takes_long(usb);
        assert_eq!(said(&windows).len(), 1);
        ejects.end(card, Answer::Went);
        assert_eq!(windows.roots(), []);
        assert_eq!(said(&windows), Vec::<String>::new());
    }

    /// What is asked for once more is not ejected twice: the second answer would come first, and end
    /// what still waits for the first.
    #[test]
    fn a_disk_on_its_way_is_not_asked_for_again() {
        let ejects = Ejects::default();
        let id = ejects.begin(&[root("usb")], "USB").expect("it goes");
        ejects.goes_with(id, &[root("store")], "USB, 보관");
        assert!(ejects.has(&root("store").join("a").expect("a name")));
        let note = [(id, words::eject_going("USB, 보관"))];
        assert_eq!(ejects.begin(&[root("store")], "보관"), None);
        assert_eq!(ejects.notes(), note, "it says so at once");
        ejects.close_note(id);
        assert_eq!(ejects.notes(), []);
        assert!(ejects.has(&root("usb")), "it goes all the same");
        assert_eq!(ejects.begin(&[root("usb")], "USB"), None);
        assert_eq!(ejects.notes(), note);
        ejects.end(id, Answer::Went);
        assert!(ejects.begin(&[root("usb")], "USB").is_some());
    }

    /// Nobody answers for that disk any more, so that nothing but the user takes the warning away: not
    /// another disk, nor the same one when it stays.
    #[test]
    fn a_disk_that_may_still_be_written_to_says_so_until_the_user_closes_it() {
        let ejects = Ejects::default();
        let usb = ejects.begin(&[root("usb")], "USB").expect("it goes");
        ejects.end(usb, Answer::Unsure);
        assert_eq!(ejects.roots(), [], "it can be asked for again");
        assert!(!ejects.has(&root("usb")));
        let unsure = [(usb, words::eject_unfinished("USB"))];
        assert_eq!(ejects.notes(), unsure);
        let card = ejects.begin(&[root("card")], "카드").expect("it goes");
        ejects.end(card, Answer::Went);
        assert_eq!(ejects.notes(), unsure);
        let again = ejects.begin(&[root("usb")], "USB").expect("it goes again");
        assert_eq!(ejects.roots(), [root("usb")]);
        ejects.takes_long(again);
        assert_eq!(said(&ejects)[1..], [words::eject_going("USB")]);
        ejects.end(again, Answer::Stays);
        assert_eq!(ejects.notes(), unsure);
        ejects.close_note(usb);
        assert_eq!(ejects.notes(), []);
    }

    /// Two notes must not say that a disk can be unplugged and that it cannot: the last answer for it
    /// is the one that counts, whichever of its volumes was asked for.
    #[test]
    fn a_disk_that_is_answered_for_again_is_not_warned_of_twice() {
        let ejects = Ejects::default();
        let begin = |names: &[&str]| {
            let roots: Vec<VPath> = names.iter().map(|name| root(name)).collect();
            let disk = ejects.begin(&roots, &names.join(", "));
            disk.expect("it goes")
        };
        let first = begin(&["usb", "store"]);
        ejects.end(first, Answer::Unsure);
        let card = begin(&["card"]);
        ejects.end(card, Answer::Unsure);
        let other = (card, words::eject_unfinished("card"));

        let second = begin(&["store"]);
        ejects.end(second, Answer::Unsure);
        let once = (second, words::eject_unfinished("store"));
        assert_eq!(ejects.notes(), [other.clone(), once]);
        // The volume that it was known by came to light later.
        let third = begin(&["usb"]);
        ejects.goes_with(third, &[root("store")], "usb, store");
        ejects.end(third, Answer::Went);
        assert_eq!(ejects.notes(), [other]);
    }
}
