//! Who may have written a document, by its first lines.

use std::collections::HashSet;
use std::sync::LazyLock;

use super::look::Look;
use super::marks::{Word, word};
use super::names::Found;
use super::seen::Seen;
use super::{Matcher, Why};
use crate::paste::Role;
use crate::words::WORDS;

/// As much of a text as is looked at.
const MOST_LETTERS: usize = 4_000;
/// How many pupils are proposed.
const MOST: usize = 3;
/// In how many lines of the text a name that stands by itself is rather the writer's.
const HEAD: usize = 5;
/// What is between two cells of a table.
const CELL: char = '|';

/// What stands over or before a name: `이름`, `성명`.
static LABELS: LazyLock<HashSet<Word>> = LazyLock::new(|| {
    let heads = WORDS
        .heads
        .iter()
        .filter(|(_, (role, _))| *role == Role::Name);
    heads.map(|(text, _)| word(text)).collect()
});

/// How much says that a name is the writer's.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Weight {
    Mentioned,
    AtTheHead,
    Alone,
    Signed,
}

/// A pupil with the words that name them.
struct Writer {
    owner: usize,
    weight: Weight,
    words: String,
}

/// The pupils named in `text`, the likeliest first, with what names them.
pub(super) fn named(all: &Matcher, text: &str) -> Vec<(usize, String)> {
    let text: String = text.chars().take(MOST_LETTERS).collect();
    let text = crate::key::tidy(&text.replace('\t', "|"));
    let mut writers: Vec<Writer> = Vec::new();
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    for (at, line) in lines.enumerate() {
        let seen = Seen::new(line);
        let look = Look::new(all, &seen.text, &seen.text);
        for found in &look.found {
            let Some((weight, from, to)) = weigh(&look, found, at < HEAD) else {
                continue;
            };
            for owner in look.settled(found).owners {
                let before = writers.iter().position(|writer| writer.owner == owner);
                if before.is_some_and(|before| writers[before].weight >= weight) {
                    continue;
                }
                let writer = Writer {
                    owner,
                    weight,
                    words: words(&seen.shown[from..to]),
                };
                match before {
                    Some(before) => writers[before] = writer,
                    None => writers.push(writer),
                }
            }
        }
    }
    // Who signed it did not write about the others for nothing.
    if writers.iter().any(|writer| writer.weight >= Weight::Alone) {
        writers.retain(|writer| writer.weight >= Weight::Alone);
    }
    writers.sort_by_key(|writer| std::cmp::Reverse(writer.weight));
    let writers = writers.into_iter().take(MOST);
    writers.map(|writer| (writer.owner, writer.words)).collect()
}

/// How much `found` says, and from where to where the words stand that say it.
fn weigh(look: &Look<'_>, found: &Found, is_head: bool) -> Option<(Weight, usize, usize)> {
    if let Some(own) = look.own(found) {
        let (from, to) = (own.from.min(found.from), own.to.max(found.to));
        return Some((Weight::Signed, from, to));
    }
    if let Some(from) = label(&look.text[..found.from]) {
        // `이름(이바다)`: with the bracket that closes.
        let is_open = look.text[from..found.from].contains(&'(');
        let closes = is_open && look.text.get(found.to) == Some(&')');
        return Some((Weight::Signed, from, found.to + usize::from(closes)));
    }
    let is_end = |c: &char| *c == CELL;
    let from = look.text[..found.from]
        .iter()
        .rposition(is_end)
        .map_or(0, |at| at + 1);
    let rest = &look.text[found.to..];
    let to = found.to + rest.iter().position(is_end).unwrap_or(rest.len());
    let others = look.text[from..found.from]
        .iter()
        .chain(&look.text[found.to..to]);
    let weight = if !others.into_iter().any(|c| c.is_alphanumeric()) {
        Weight::Alone
    } else if look.doubt(found) == Some(Why::InAWord) {
        return None;
    } else if is_head && look.stands(found) && look.doubt(found).is_none() {
        Weight::AtTheHead
    } else {
        Weight::Mentioned
    };
    Some((weight, found.from, found.to))
}

/// Where the word begins that says that a name comes, when `before` ends with one: `이 름 :`.
fn label(before: &[char]) -> Option<usize> {
    let letters = before
        .iter()
        .enumerate()
        .filter(|(_, c)| c.is_alphanumeric());
    let letters: Vec<(usize, char)> = letters.map(|(at, c)| (at, *c)).collect();
    let longest = LABELS.iter().map(|label| label.len()).max().unwrap_or(0);
    (2..=longest.min(letters.len())).rev().find_map(|length| {
        let (rest, last) = letters.split_at(letters.len() - length);
        let text: Vec<char> = last.iter().map(|(_, c)| *c).collect();
        let from = last[0].0;
        let is_whole = rest.last().is_none_or(|(at, _)| at + 1 < from);
        (is_whole && LABELS.contains(text.as_slice())).then_some(from)
    })
}

/// The words as they are shown, in one line.
fn words(shown: &[char]) -> String {
    let text = shown.iter().map(|c| if *c == CELL { ' ' } else { *c });
    let text: String = text.collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
