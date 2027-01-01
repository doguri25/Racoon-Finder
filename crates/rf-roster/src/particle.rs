//! What is joined to a word: particles that go by its last sound (`민수는`, `하늘은`), and the words that
//! things are counted in (`3명`).
//!
//! Who writes `학생1은` does not know whose name comes there. With the name in its place the particle has to
//! be the other one half of the time.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::key::final_of;
use crate::names::is_particle;
use crate::words::{WORDS, words};

const PAIRS: &str = include_str!("words/pairs.txt");
const COUNTS: &str = include_str!("words/counts.txt");

/// The most syllables of what is known here, with a particle behind it.
pub(crate) const LONGEST: usize = 9;
/// ㄹ, as a syllable ends with it.
const LIEUL: u32 = 8;

/// A particle with two forms.
struct Pair {
    /// Behind a consonant, and behind a vowel.
    closed: &'static str,
    open: &'static str,
    may_go_on: bool,
    /// ㄹ counts as a vowel.
    is_way: bool,
}

struct Joined {
    pairs: Vec<Pair>,
    behind: HashSet<&'static str>,
    counts: Vec<&'static str>,
    either: Vec<&'static str>,
    more: Vec<&'static str>,
}

/// Whether a number is one of things, by what is joined to it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Count {
    No,
    /// It is, or the number stands for somebody of whom this is said: `1인`, `1번`.
    Either,
    Yes,
}

static JOINED: LazyLock<Joined> = LazyLock::new(|| {
    let sections = [
        ("pair", false, false),
        ("long", true, false),
        ("way", true, true),
    ];
    let pairs = sections
        .into_iter()
        .flat_map(|(section, may_go_on, is_way)| {
            let pairs = words(PAIRS, section).filter_map(|line| line.split_once(' '));
            pairs.map(move |(closed, open)| Pair {
                closed,
                open,
                may_go_on,
                is_way,
            })
        });
    Joined {
        pairs: pairs.collect(),
        behind: words(PAIRS, "behind").collect(),
        counts: words(COUNTS, "count").collect(),
        either: words(COUNTS, "either").collect(),
        more: words(COUNTS, "more").collect(),
    }
});

/// What `joined` has to be behind a word that ends with the syllable `last`; `None` when it is right as it
/// is, or is none of these particles.
pub(crate) fn mended(last: char, joined: &str) -> Option<String> {
    let sound = final_of(last)?;
    JOINED.pairs.iter().find_map(|pair| {
        let is_open = sound == 0 || (pair.is_way && sound == LIEUL);
        let (right, wrong) = if is_open {
            (pair.open, pair.closed)
        } else {
            (pair.closed, pair.open)
        };
        let rest = joined.strip_prefix(wrong)?;
        let is_it = rest.is_empty() || (pair.may_go_on && JOINED.behind.contains(rest));
        is_it.then(|| format!("{right}{rest}"))
    })
}

/// Whether `joined`, behind a number, says what was counted.
pub(crate) fn count(joined: &str) -> Count {
    let rests = |words: &'static [&str]| words.iter().filter_map(|word| joined.strip_prefix(word));
    let has_more = |rest: &str| {
        let mut more = JOINED.more.iter();
        more.any(|word| rest.strip_prefix(word).is_some_and(is_particle))
    };
    let is_count = |rest: &str| is_particle(rest) || has_more(rest);
    if rests(&JOINED.counts).any(is_count) || rests(&JOINED.either).any(has_more) {
        Count::Yes
    } else if rests(&JOINED.either).any(is_particle) {
        Count::Either
    } else {
        Count::No
    }
}

/// `joined` without the word behind a number that the number before it ends with: `번으로` behind `15번`.
/// `None` when it has none.
pub(crate) fn undoubled<'a>(back: &str, joined: &'a str) -> Option<&'a str> {
    let digits = back.strip_suffix(WORDS.number)?;
    let rest = joined.strip_prefix(WORDS.number)?;
    (digits.ends_with(|c: char| c.is_ascii_digit()) && count(joined) == Count::Either)
        .then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key;

    #[test]
    fn every_section_is_read_and_every_word_is_written_as_it_is_compared() {
        for (file, sections) in [
            (PAIRS, &["pair", "long", "way", "behind"][..]),
            (COUNTS, &["count", "either", "more"]),
        ] {
            let mut count = 0;
            for section in sections {
                let all: Vec<_> = words(file, section).collect();
                assert!(!all.is_empty(), "[{section}] is empty");
                let different: HashSet<_> = all.iter().collect();
                assert_eq!(different.len(), all.len(), "[{section}] has a word twice");
                for word in all.iter().flat_map(|line| line.split(' ')) {
                    assert_eq!(key(word), word, "[{section}]");
                    assert!(word.chars().count() <= LONGEST);
                }
                count += all.len();
            }
            let lines = file.lines().map(str::trim);
            let lines = lines.filter(|line| !line.is_empty() && !line.starts_with(['#', '[']));
            assert_eq!(lines.count(), count, "a section nobody reads");
        }
        assert_eq!(JOINED.pairs.len(), 7);
    }

    #[test]
    fn a_particle_goes_by_the_last_sound() {
        for (last, joined, right) in [
            ('수', "은", Some("는")),
            ('수', "는", None),
            ('솔', "는", Some("은")),
            ('솔', "으로", Some("로")),
            ('솔', "로", None),
            ('별', "으로서는", Some("로서는")),
            ('음', "로", Some("으로")),
            ('수', "과도", Some("와도")),
            ('수', "은행", None),
            ('수', "이다", None),
            ('수', "", None),
            ('A', "은", None),
        ] {
            assert_eq!(mended(last, joined).as_deref(), right, "{last}{joined}");
        }
    }

    #[test]
    fn a_count_is_a_word_of_its_own() {
        for joined in [
            "명",
            "명이",
            "명은",
            "여명",
            "명씩",
            "인당",
            "인은",
            "인이상",
            "장을",
            "번째는",
            "번씩",
        ] {
            assert!(count(joined) == Count::Yes, "{joined}");
        }
        for joined in ["인", "인가", "인만큼", "번", "번으로", "쪽은"] {
            assert!(count(joined) == Count::Either, "{joined}");
        }
        for joined in ["", "명단", "번호", "은", "이", "개나리", "인지", "쪽에서"] {
            assert!(count(joined) == Count::No, "{joined}");
        }
    }

    #[test]
    fn a_number_is_called_one_once() {
        for (back, joined, rest) in [
            ("15번", "번", Some("")),
            ("15번", "번으로", Some("으로")),
            ("15번", "번째", None),
            ("15", "번", None),
            ("김번", "번", None),
            ("15번", "은", None),
        ] {
            assert_eq!(undoubled(back, joined), rest, "{back}{joined}");
        }
    }
}
