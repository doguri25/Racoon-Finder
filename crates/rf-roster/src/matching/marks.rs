//! The words that say what a name or a number in the name of a file is. They are in `words/ends.txt`,
//! `words/both.txt` and `words/system.txt`, and each section there says what it is for.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::words::{WORDS, words};

const ENDS: &str = include_str!("../words/ends.txt");
const BOTH: &str = include_str!("../words/both.txt");
const SYSTEM: &str = include_str!("../words/system.txt");

/// A word, letter by letter: a text is looked at by its letters here, so that no place in it can be one
/// where it may not be cut.
pub(super) type Word = Box<[char]>;

/// The files, read once.
pub(super) static MARKS: LazyLock<Marks> = LazyLock::new(Marks::read);

pub(super) struct Marks {
    pub(super) end: HashSet<Word>,
    pub(super) counted: HashSet<Word>,
    pub(super) unit: Vec<Word>,
    pub(super) unit_alone: Vec<Word>,
    pub(super) asked: Vec<Word>,
    pub(super) task: Vec<Word>,
    pub(super) to: Vec<Word>,
    pub(super) to_all: HashSet<Word>,
    pub(super) friend: HashSet<Word>,
    pub(super) and: HashSet<Word>,
    pub(super) of: HashSet<Word>,
    school: HashSet<Word>,
    verb: HashSet<Word>,
    pub(super) about: Vec<Word>,
    pub(super) told_of: Vec<Word>,
    pub(super) group: Vec<Word>,
    pub(super) group_number: Vec<Word>,
    /// What stands behind the number of a grade, a room and a pupil.
    pub(super) grade: Word,
    pub(super) room: Word,
    pub(super) number: Word,

    /// Words that may be the whole name of a pupil.
    pub(super) both: HashSet<Word>,
    pub(super) given: HashSet<Word>,
    pub(super) firm: HashSet<Word>,
    pub(super) behind: HashSet<Word>,

    /// Words of three letters and more that hide a name within them, by their first two letters.
    hiding: HashMap<[char; 2], Vec<Word>>,
    /// Everything that is known to be a word, whatever it says.
    known: HashSet<Word>,
}

impl Marks {
    fn read() -> Marks {
        let list = |file, section| words(file, section).map(word).collect::<Vec<Word>>();
        let set = |file, section| words(file, section).map(word).collect::<HashSet<Word>>();
        let common = || WORDS.common.iter().map(|text| word(text));
        let both = set(BOTH, "");
        let mut hiding: HashMap<[char; 2], Vec<Word>> = HashMap::new();
        for long in common().chain(both.iter().cloned()) {
            if let [first, second, _, ..] = *long {
                hiding.entry([first, second]).or_default().push(long);
            }
        }
        let known = ["end", "counted", "about", "told-of", "group", "friend"];
        let known = known.into_iter().flat_map(|section| list(ENDS, section));
        let known = known.chain(common()).chain(both.iter().cloned());
        Marks {
            end: set(ENDS, "end"),
            counted: set(ENDS, "counted"),
            unit: list(ENDS, "unit"),
            unit_alone: list(ENDS, "unit-alone"),
            asked: list(ENDS, "asked"),
            task: list(ENDS, "task"),
            to: list(ENDS, "to"),
            to_all: set(ENDS, "to-all"),
            friend: set(ENDS, "friend"),
            and: set(ENDS, "and"),
            of: set(ENDS, "of"),
            school: set(ENDS, "school"),
            verb: set(ENDS, "verb"),
            about: list(ENDS, "about"),
            told_of: list(ENDS, "told-of"),
            group: list(ENDS, "group"),
            group_number: list(ENDS, "group-number"),
            grade: word(WORDS.grade),
            room: word(WORDS.room),
            number: word(WORDS.number),
            given: set(BOTH, "given"),
            firm: set(BOTH, "firm"),
            behind: set(BOTH, "behind"),
            known: known.collect(),
            both,
            hiding,
        }
    }

    /// The longest word that hides a shorter name and starts where `text` does; its length.
    pub(super) fn hiding_at(&self, text: &[char]) -> Option<usize> {
        let &[first, second, ..] = text else {
            return None;
        };
        let words = self.hiding.get(&[first, second])?;
        let fitting = words.iter().filter(|word| text.starts_with(word));
        fitting.map(|word| word.len()).max()
    }

    /// Whether `text` ends with the name of a work (`독서록`, `숙제`), behind which a name may be joined.
    pub(super) fn ends_with_work(&self, text: &[char]) -> bool {
        let mut ends = (0..text.len().saturating_sub(1)).map(|at| &text[at..]);
        ends.any(|end| self.counted.contains(end) || self.end.contains(end))
    }

    /// Whether `text` starts with a word of two letters or more that is known.
    pub(super) fn starts_known(&self, text: &[char]) -> bool {
        (2..=text.len()).any(|to| self.known.contains(&text[..to]))
    }

    pub(super) fn is_known(&self, text: &[char]) -> bool {
        self.known.contains(text)
    }

    /// Whether `text`, which stands behind a name, makes a school of it.
    pub(super) fn is_school(&self, text: &[char]) -> bool {
        self.school.iter().any(|word| text.starts_with(word))
    }

    /// Whether `text` is a word that is known and the letter that makes a verb of it.
    pub(super) fn is_verb(&self, text: &[char]) -> bool {
        self.verb.iter().any(|end| {
            let end: &[char] = end;
            text.strip_suffix(end)
                .is_some_and(|word| self.is_known(word))
        })
    }
}

pub(super) fn word(text: &str) -> Word {
    text.chars().collect()
}

/// Whether `name` is a file that a system or a program left behind, and no work of a pupil.
pub(super) fn is_left_behind(name: &str) -> bool {
    let key = crate::key(name);
    let is_icon = |word| key == word && name.ends_with('\r');
    words(SYSTEM, "whole").any(|word| key == word)
        || words(SYSTEM, "start").any(|word| key.starts_with(word))
        || words(SYSTEM, "line-end").any(is_icon)
}

/// Whether `word` stands anywhere in `text`.
pub(super) fn holds(text: &[char], word: &[char]) -> bool {
    !word.is_empty() && text.windows(word.len()).any(|part| part == word)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key;

    #[test]
    fn every_section_is_read_and_every_word_is_written_as_it_is_compared() {
        let sections: [(&str, &[&str]); 3] = [
            (
                ENDS,
                &[
                    "end",
                    "counted",
                    "unit",
                    "unit-alone",
                    "asked",
                    "task",
                    "to",
                    "to-all",
                    "friend",
                    "and",
                    "of",
                    "school",
                    "verb",
                    "about",
                    "told-of",
                    "group",
                    "group-number",
                ],
            ),
            (BOTH, &["", "given", "firm", "behind"]),
            (SYSTEM, &["whole", "start", "line-end"]),
        ];
        for (file, names) in sections {
            let mut told = 0;
            for name in names {
                let all: Vec<_> = words(file, name).collect();
                assert!(!all.is_empty(), "[{name}] is empty");
                let different: HashSet<_> = all.iter().collect();
                let twice = all
                    .iter()
                    .filter(|word| all.iter().filter(|other| other == word).count() > 1);
                assert_eq!(
                    different.len(),
                    all.len(),
                    "[{name}] {:?}",
                    twice.collect::<Vec<_>>()
                );
                for word in &all {
                    assert_eq!(&key(word), word, "[{name}]");
                }
                told += all.len();
            }
            let lines = file.lines().map(str::trim);
            let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(['#', '[']));
            assert_eq!(lines.count(), told, "a section nobody reads: {names:?}");
        }
    }

    #[test]
    fn what_ends_a_name_hides_none() {
        // `수정` is a given name: behind a family name it is no end.
        for word in &MARKS.end {
            assert!(word.len() > 1);
        }
        assert!(MARKS.hiding_at(&word("이수증")).is_some());
        assert!(MARKS.hiding_at(&word("이수")).is_none());
    }
}
