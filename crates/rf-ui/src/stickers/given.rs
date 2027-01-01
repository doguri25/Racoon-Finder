//! What the user did to the sticker of an item in this run, one change after another. A job that is under way
//! then tells only once it has ended that it has brought a file to the place, which shows there all the while
//! without its own label and tags. What was done to the place since the job began is done to those then
//! ([`carried`]), so that a label given to the file takes none of its tags, and a tag not its label.

use std::time::SystemTime;

use super::{Sticker, Tag};

/// The most changes of one item that are told apart by when they were made.
const MOST_CHANGES: usize = 8;

/// When each change was made, and what the item wore until then; the oldest first. No file has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Given(Vec<(SystemTime, Sticker)>);

impl Given {
    /// The item, which wore `was`, wears something else from `at` on.
    pub(super) fn note(&mut self, at: SystemTime, was: Sticker) {
        while self.0.len() >= MOST_CHANGES {
            // The two oldest are one from now on, made when the later of them was.
            let (_, was) = self.0.remove(0);
            self.0[0].1 = was;
        }
        // By far the most items have one.
        self.0.reserve_exact(1);
        self.0.push((at, was));
    }

    /// What the item wore before all that was changed since `then`; `None` when nothing was.
    pub(super) fn since(&self, then: SystemTime) -> Option<&Sticker> {
        let first = self.0.iter().find(|(at, _)| *at >= then);
        first.map(|(_, was)| was)
    }

    /// Of an item that is made of two, of which the `other` has these: all that it wears counts as given.
    pub(super) fn of_both(&self, other: &Given) -> Given {
        let all = self.0.iter().chain(&other.0);
        let last = all.map(|(at, _)| (*at, Sticker::default()));
        Given(last.max_by_key(|(at, _)| *at).into_iter().collect())
    }
}

/// What an item that wears `on` wears once that is done to it which has made `is` of `was`: it gets the label
/// when that was changed, or loses it, and the tags that were added, and loses those that were taken off.
pub(super) fn carried(was: &Sticker, is: &Sticker, on: &Sticker) -> Sticker {
    let label = if is.label == was.label {
        on.label
    } else {
        is.label
    };
    let stays = |tag: &&Tag| !was.tags.contains(tag) || is.tags.contains(tag);
    let new = |tag: &&Tag| !was.tags.contains(tag) && !on.tags.contains(tag);
    let tags = on.tags.iter().filter(stays);
    let tags = tags.chain(is.tags.iter().filter(new)).cloned().collect();
    Sticker { label, tags }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::super::Label;
    use super::super::tests::tag;
    use super::*;

    fn sticker(label: Option<Label>, tags: &[&str]) -> Sticker {
        Sticker {
            label,
            tags: tags.iter().map(|text| tag(text)).collect(),
        }
    }

    /// So many seconds after the first of all.
    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn only_what_was_changed_is_carried() {
        let (red, blue) = (Some(Label::Red), Some(Label::Blue));
        let was = sticker(red, &["a", "b"]);
        let on = sticker(blue, &["b", "c"]);
        for (is, then) in [
            (was.clone(), on.clone()),
            (sticker(None, &["a", "b"]), sticker(None, &["b", "c"])),
            (
                sticker(Some(Label::Gray), &["a", "b"]),
                sticker(Some(Label::Gray), &["b", "c"]),
            ),
            // One that it has already is there once.
            (
                sticker(red, &["a", "b", "c", "d"]),
                sticker(blue, &["b", "c", "d"]),
            ),
            (sticker(red, &["a"]), sticker(blue, &["c"])),
            (sticker(None, &[]), sticker(None, &["c"])),
        ] {
            assert_eq!(carried(&was, &is, &on), then, "{is:?}");
        }
    }

    #[test]
    fn a_change_counts_from_when_it_was_made() {
        let red = sticker(Some(Label::Red), &[]);
        let mut given = Given::default();
        assert_eq!(given.since(at(0)), None);
        given.note(at(10), Sticker::default());
        given.note(at(20), red.clone());
        assert_eq!(given.since(at(10)), Some(&Sticker::default()));
        assert_eq!(given.since(at(11)), Some(&red));
        assert_eq!(given.since(at(21)), None);

        // Of an item made of two, nobody can tell any more.
        let joined = given.of_both(&Given::default());
        assert_eq!(joined.since(at(20)), Some(&Sticker::default()));
        assert_eq!(joined.since(at(21)), None);
        assert_eq!(
            Given::default().of_both(&Given::default()),
            Given::default()
        );
    }

    /// Someone who turns one label on and off all day fills no memory with it, and nothing of it is lost.
    #[test]
    fn very_many_changes_are_kept_as_few() {
        let worn = |number: u64| sticker(None, &[&number.to_string()]);
        let mut given = Given::default();
        for number in 0..100 {
            given.note(at(number), worn(number));
        }
        assert_eq!(given.0.len(), MOST_CHANGES);
        assert_eq!(given.since(at(99)), Some(&worn(99)));
        assert_eq!(given.since(at(98)), Some(&worn(98)));
        // What is not told apart any more counts as later than it was.
        assert_eq!(given.since(at(50)), Some(&worn(0)));
        assert_eq!(given.since(at(0)), Some(&worn(0)));
    }
}
