//! Which names stand near a word about health, trouble or money. Such a word alone says nothing of anybody.

use std::collections::HashSet;
use std::ops::Range;

/// How many letters may be between such a word and a name in another line.
const NEAR: usize = 50;

/// Those of `names` that stand in the line of one of `words` or near it. All are in the order of their places.
pub(super) fn near(
    text: &str,
    words: &[Range<usize>],
    names: &[(Range<usize>, u32)],
) -> HashSet<u32> {
    let mut all = HashSet::new();
    let mut line = 0..0;
    // The first name that no window before has reached.
    let mut first = 0;
    for word in words {
        if line.end <= word.start {
            let before = text.get(..word.start).unwrap_or_default();
            let behind = text.get(word.end..).unwrap_or_default();
            let begin = before.rfind(is_end).map_or(0, |end| end + 1);
            let end = behind.find(is_end).unwrap_or(behind.len());
            line = begin..word.end + end;
        }
        let before = text.get(..word.start).unwrap_or_default();
        let behind = text.get(word.end..).unwrap_or_default();
        let letters = before.char_indices().rev().filter(|(_, c)| is_letter(*c));
        let from = letters.take(NEAR).last().map_or(0, |(at, _)| at);
        let mut letters = behind.char_indices().filter(|(_, c)| is_letter(*c));
        let to = letters
            .nth(NEAR)
            .map_or(text.len(), |(at, _)| word.end + at);
        let (from, to) = (from.min(line.start), to.max(line.end));
        while let Some((at, what)) = names.get(first).filter(|(at, _)| at.start <= to) {
            if at.end >= from {
                all.insert(*what);
            }
            first += 1;
        }
    }
    all
}

fn is_letter(c: char) -> bool {
    !c.is_whitespace()
}

fn is_end(c: char) -> bool {
    matches!(c, '\n' | '\r')
}
