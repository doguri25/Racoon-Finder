//! Words that may hurt a pupil. Alone they say nothing: every letter about health and every plan of lessons
//! has them.

use std::sync::LazyLock;

use super::{Found, Grade, Kind, Look};
use crate::fold::{Folded, Gap, Lexicon};
use crate::key::is_syllable;
use crate::words::words;

const SENSITIVE: &str = include_str!("../words/sensitive.txt");

/// How many letters may be between such a word and the name.
const NEAR: usize = 50;
/// How many names on each side are looked at.
const MOST: usize = 16;

/// The words, and whether each counts only where it begins one.
static WRITTEN: LazyLock<Lexicon<bool>> = LazyLock::new(|| {
    let all = [("in", false), ("begin", true)];
    let all = all.into_iter().flat_map(|(section, is_begin)| {
        words(SENSITIVE, section).map(move |word| (word.chars().collect(), is_begin))
    });
    Lexicon::new(all)
});

/// The letters of each such word.
pub(super) fn words_of(folded: &Folded) -> Vec<(usize, usize)> {
    let mut all = Vec::new();
    let mut found = Vec::new();
    let mut at = 0;
    while at < folded.letters.len() {
        WRITTEN.at(&folded.letters, at, Gap::Space, &mut found);
        let is_inside = || folded.joined_before(at).is_some_and(is_syllable);
        let is_latin = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphabetic());
        let word = found.iter().rev().find(|(word, is_begin)| {
            let is_cut = word[0].is_ascii_alphabetic()
                && (is_latin(folded.joined_before(at))
                    || is_latin(folded.joined_behind(at + word.len())));
            !is_cut && (!*is_begin || !is_inside())
        });
        match word {
            Some((word, _)) => {
                all.push((at, at + word.len()));
                at += word.len();
            }
            None => at += 1,
        }
    }
    all
}

/// Finds those that stand near the name of a pupil.
pub(super) fn find(look: &mut Look<'_>) {
    for (from, to) in words_of(&look.near.folded) {
        if is_near_pupil(look, from, to) {
            look.take(Found {
                from,
                to,
                kind: Kind::Sensitive,
                grade: Grade::Ask,
            });
        }
    }
}

fn is_near_pupil(look: &Look<'_>, from: usize, to: usize) -> bool {
    // The line, or the row, that the word is in.
    let line = look.near.line(from);
    let next = look.named.partition_point(|named| named.from < from);
    // A name within another word is most likely none: `정의로운`.
    let (before, behind) = look.named.split_at(next);
    let before = before.iter().rev().take(MOST).find(|named| named.is_word);
    let behind = behind.iter().take(MOST).find(|named| named.is_word);
    before.is_some_and(|named| named.to + NEAR >= from || named.from >= line.start)
        || behind.is_some_and(|named| named.from <= to + NEAR || named.to <= line.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key;

    #[test]
    fn every_word_is_written_as_it_is_compared() {
        let lines = SENSITIVE.lines().map(str::trim);
        let lines: Vec<_> = lines
            .filter(|line| !line.is_empty() && !line.starts_with(['#', '[']))
            .collect();
        assert_eq!(
            WRITTEN.len(),
            lines.len(),
            "a word twice, or a section nobody reads"
        );
        for word in lines {
            assert_eq!(key(word), word);
        }
    }
}
