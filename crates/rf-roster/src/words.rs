//! The Korean words that the reading goes by. They are in `words/*.txt`, a word a line in `[sections]`, so
//! that the code holds none and a new one needs no code.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::paste::Role;

const HEADS: &str = include_str!("words/heads.txt");
const TOTALS: &str = include_str!("words/totals.txt");
const LEFT: &str = include_str!("words/left.txt");
const PRIVATE: &str = include_str!("words/private.txt");
const COMMON: &str = include_str!("words/common.txt");
const FAMILY: &str = include_str!("words/family.txt");

/// The sections of `heads.txt` and what a column below one of their words is.
const ROLES: [(&str, Role); 8] = [
    ("number", Role::Number),
    ("name", Role::Name),
    ("grade", Role::Grade),
    ("room", Role::Room),
    ("school", Role::SchoolNumber),
    ("note", Role::Note),
    ("family", Role::None),
    ("other", Role::None),
];

/// The files, read once.
pub(crate) static WORDS: LazyLock<Words> = LazyLock::new(Words::read);

/// Each field is a section of a file, which says what it is for.
pub(crate) struct Words {
    /// What a word over a column tells, and its place in the file: the lower one wins.
    pub(crate) heads: HashMap<&'static str, (Role, usize)>,
    pub(crate) family_heads: HashSet<&'static str>,
    pub(crate) other_in: Vec<&'static str>,
    /// What stands behind the number of a grade, a room and a pupil in a text.
    pub(crate) grade: &'static str,
    pub(crate) room: &'static str,
    pub(crate) number: &'static str,

    pub(crate) private_in: Vec<&'static str>,
    pub(crate) private_all: HashSet<&'static str>,
    pub(crate) wide: Vec<&'static str>,
    pub(crate) narrow: Vec<&'static str>,
    pub(crate) road: Vec<&'static str>,
    pub(crate) house: &'static str,
    pub(crate) flat: &'static str,
    pub(crate) day: Vec<&'static str>,
    pub(crate) born: &'static str,

    pub(crate) totals: HashSet<&'static str>,
    pub(crate) first: HashSet<&'static str>,
    pub(crate) nobody: HashSet<&'static str>,
    /// The longest first, so that one that ends with another is taken whole.
    pub(crate) list: Vec<&'static str>,

    pub(crate) sex: HashSet<&'static str>,
    pub(crate) behind: HashSet<&'static str>,

    pub(crate) left: Vec<&'static str>,
    pub(crate) but: Vec<&'static str>,

    pub(crate) common: HashSet<&'static str>,
    pub(crate) family: HashSet<&'static str>,
    pub(crate) families: HashSet<&'static str>,
}

impl Words {
    fn read() -> Words {
        let mut heads = HashMap::new();
        for (section, role) in ROLES {
            for word in words(HEADS, section) {
                let place = heads.len();
                heads.entry(word).or_insert((role, place));
            }
        }
        let first_of = |file, section| words(file, section).next().unwrap_or_default();
        let mut list: Vec<&str> = words(TOTALS, "list").collect();
        list.sort_by_key(|word| std::cmp::Reverse(word.len()));
        Words {
            heads,
            family_heads: words(HEADS, "family").collect(),
            other_in: words(HEADS, "other-in").collect(),
            grade: first_of(HEADS, "grade"),
            room: first_of(HEADS, "room"),
            number: first_of(HEADS, "behind-number"),
            private_in: words(PRIVATE, "in").collect(),
            private_all: words(PRIVATE, "all").collect(),
            wide: words(PRIVATE, "wide").collect(),
            narrow: words(PRIVATE, "narrow").collect(),
            road: words(PRIVATE, "road").collect(),
            house: first_of(PRIVATE, "house"),
            flat: first_of(PRIVATE, "flat"),
            day: words(PRIVATE, "day").collect(),
            born: first_of(PRIVATE, "born"),
            totals: words(TOTALS, "all").collect(),
            first: words(TOTALS, "first").collect(),
            nobody: words(TOTALS, "nobody").collect(),
            list,

            sex: words(TOTALS, "sex").collect(),
            behind: words(TOTALS, "behind").collect(),
            left: words(LEFT, "left").collect(),
            but: words(LEFT, "but").collect(),
            common: words(COMMON, "").collect(),
            family: words(FAMILY, "").collect(),
            families: words(FAMILY, "one").collect(),
        }
    }
}

/// The words of `[section]` of a file; those above the first section for an empty name.
pub(crate) fn words(
    file: &'static str,
    section: &'static str,
) -> impl Iterator<Item = &'static str> {
    let mut within = section.is_empty();
    file.lines().filter_map(move |line| {
        let line = line.trim();
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            within = name == section;
            return None;
        }
        (within && !line.is_empty() && !line.starts_with('#')).then_some(line)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key;

    #[test]
    fn every_section_is_there_and_every_word_is_written_as_it_is_compared() {
        let sections: [(&str, &[&str]); 6] = [
            (
                HEADS,
                &[
                    "number",
                    "behind-number",
                    "name",
                    "grade",
                    "room",
                    "school",
                    "note",
                    "family",
                    "other",
                    "other-in",
                ],
            ),
            (
                PRIVATE,
                &[
                    "in", "all", "wide", "narrow", "road", "house", "flat", "day", "born",
                ],
            ),
            (TOTALS, &["all", "first", "nobody", "list", "sex", "behind"]),
            (LEFT, &["left", "but"]),
            (COMMON, &[""]),
            (FAMILY, &["", "one"]),
        ];
        for (file, names) in sections {
            let mut told = 0;
            for name in names {
                let all: Vec<_> = words(file, name).collect();
                assert!(!all.is_empty(), "[{name}] is empty");
                let different: HashSet<_> = all.iter().collect();
                assert_eq!(different.len(), all.len(), "a word is twice in [{name}]");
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
    fn a_word_over_a_column_has_one_meaning() {
        let all = ROLES.iter().flat_map(|(section, _)| words(HEADS, section));
        assert_eq!(all.count(), WORDS.heads.len());
    }

    #[test]
    fn common_words_hide_no_short_name() {
        // `이수` and `정의` are names of pupils too: only what is longer than they are may be here.
        assert!(WORDS.common.iter().all(|word| word.chars().count() > 2));
        assert!(WORDS.common.contains("이수증"));
        assert!(WORDS.common.contains("저녁노을"));
    }
}
