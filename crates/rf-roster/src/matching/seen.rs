//! The name of a file, letter by letter, as it is looked at and as it was written.

use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use super::marks::{MARKS, Word};
use crate::key::{is_syllable, tidy};
use crate::letters::{LIKE_A_DOT, LIKE_A_HYPHEN, PART_LIKE_A_DOT};

/// The most letters of an ending (`crdownload`).
const LONGEST_ENDING: usize = 10;

/// A text with one place for each letter in both writings.
pub(super) struct Seen {
    /// As it was written, but with its letters joined and one space for several.
    pub(super) shown: Vec<char>,
    /// As it is compared: small letters without accents, and one sign for all that look like it.
    pub(super) text: Vec<char>,
}

impl Seen {
    pub(super) fn new(text: &str) -> Seen {
        let mut seen = Seen {
            shown: Vec::with_capacity(text.len()),
            text: Vec::with_capacity(text.len()),
        };
        for c in tidy(text).chars() {
            let is_second_space = c == ' ' && seen.shown.last() == Some(&' ');
            // An accent that is left has no letter to be joined to.
            if !is_second_space && !is_combining_mark(c) {
                seen.shown.push(c);
                seen.text.push(folded(c));
            }
        }
        seen
    }
}

/// `c` as it is compared.
fn folded(c: char) -> char {
    match c {
        _ if c.is_ascii() => c.to_ascii_lowercase(),
        _ if is_syllable(c) => c,
        // The middle dot of Korean keyboards is a letter by its number.
        LIKE_A_DOT | PART_LIKE_A_DOT | '\u{30FB}' | '\u{2022}' | '\u{2027}' | '\u{2219}'
        | '\u{22C5}' | '\u{3001}' | '\u{FF65}' => '\u{B7}',
        '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{2043}' | LIKE_A_HYPHEN => '-',
        '\u{0111}' | '\u{0110}' => 'd',
        '\u{0142}' | '\u{0141}' => 'l',
        '\u{00F8}' | '\u{00D8}' => 'o',
        '\u{0131}' => 'i',
        _ => {
            let plain = std::iter::once(c).nfd().next().unwrap_or(c);
            let mut small = plain.to_lowercase();
            match (small.next(), small.next()) {
                (Some(one), None) => one,
                _ => plain,
            }
        }
    }
}

/// The letters of a name as it is compared, and before which of them a space, a hyphen or nothing may
/// stand.
pub(super) fn letters(name: &str) -> (Vec<char>, Vec<bool>) {
    let mut letters = Vec::new();
    let mut breaks = Vec::new();
    let mut is_apart = false;
    for c in Seen::new(name).text {
        if !c.is_alphanumeric() {
            is_apart = true;
            continue;
        }
        // The mark behind a name (`김하늘A`) is written apart as well.
        let is_mark = c.is_ascii_alphabetic() && letters.last().is_some_and(|c| is_syllable(*c));
        breaks.push((is_apart || is_mark) && !letters.is_empty());
        letters.push(c);
        is_apart = false;
    }
    (letters, breaks)
}

/// How much of `text` stands before its ending. `15. 김하늘` has none: an ending is of small letters and
/// digits alone.
pub(super) fn stem(text: &[char]) -> usize {
    let Some(dot) = text.iter().rposition(|c| *c == '.') else {
        return text.len();
    };
    let ending = &text[dot + 1..];
    let is_of_one = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '~');
    let is_ending = ending.len() <= LONGEST_ENDING
        && ending.iter().all(is_of_one)
        && ending.iter().any(char::is_ascii_alphabetic);
    if is_ending && dot > 0 {
        dot
    } else {
        text.len()
    }
}

/// How much of the stem `text` stands before what was put behind it: `(1)`, `- 복사본`, `최종 2`.
pub(super) fn bare(text: &[char]) -> usize {
    let mut to = trimmed(text);
    if let Some(from) = short_name(&text[..to]) {
        to = trimmed(&text[..from]);
    }
    loop {
        let left = &text[..to];
        let shorter = without_copy(left).or_else(|| without_end(left));
        match shorter.map(|shorter| trimmed(&text[..shorter])) {
            // What is left has to be something.
            Some(shorter) if shorter > 0 => to = shorter,
            _ => return to,
        }
    }
}

/// The length of `text` without the separators at its end. A bracket that closes stays.
fn trimmed(text: &[char]) -> usize {
    let is_kept = |c: &char| c.is_alphanumeric() || matches!(c, ')' | ']');
    text.iter().rposition(is_kept).map_or(0, |at| at + 1)
}

/// Where the `~1` of a name begins that was made short for an old program.
pub(super) fn short_name(text: &[char]) -> Option<usize> {
    let digits = text.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    let at = text.len().checked_sub(digits + 1)?;
    (matches!(digits, 1 | 2) && text[at] == '~').then_some(at)
}

/// The length of `text` without the number of a copy: `(2)`.
fn without_copy(text: &[char]) -> Option<usize> {
    let inner = text.strip_suffix(&[')'])?;
    let digits = inner
        .iter()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .count();
    let at = inner.len().checked_sub(digits + 1)?;
    (matches!(digits, 1 | 2) && inner[at] == '(').then_some(at)
}

/// The length of `text` without one of the words of `[end]` and the number behind it.
fn without_end(text: &[char]) -> Option<usize> {
    let digits = text.iter().rev().take_while(|c| c.is_ascii_digit()).count();
    let left = text[..text.len() - digits.min(2)]
        .iter()
        .rposition(|c| *c != ' ')
        .map_or(0, |at| at + 1);
    let start = word_start(&text[..left]);
    let word = &text[start..left];
    (digits <= 2 && MARKS.end.contains(word)).then_some(start)
}

/// Where the word begins that `text` ends with; its length when it ends with none.
pub(super) fn word_start(text: &[char]) -> usize {
    let is_other = |c: &char| !c.is_alphabetic();
    text.iter().rposition(is_other).map_or(0, |at| at + 1)
}

/// How many letters `text` starts with.
pub(super) fn word_length(text: &[char]) -> usize {
    let is_other = |c: &char| !c.is_alphabetic();
    text.iter().position(is_other).unwrap_or(text.len())
}

/// The first of `words` that `text` starts with, the longest when there are several.
pub(super) fn starting(text: &[char], words: &[Word]) -> Option<usize> {
    let fitting = words.iter().filter(|word| text.starts_with(word));
    fitting.map(|word| word.len()).max()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(name: &str) -> String {
        let seen = Seen::new(name);
        let stem = &seen.text[..stem(&seen.text)];
        stem[..bare(stem)].iter().collect()
    }

    #[test]
    fn what_was_put_behind_a_name_is_gone() {
        for (name, expected) in [
            ("김하늘.hwp", "김하늘"),
            ("김하늘 (1).hwp", "김하늘"),
            ("김하늘 - 복사본 (2).hwp", "김하늘"),
            ("김하늘 최종 진짜최종2.hwp", "김하늘"),
            ("김하늘_final_v2.hwp", "김하늘_final_v2"),
            ("김하늘~1.HWP", "김하늘"),
            ("김하늘….hwp", "김하늘"),
            // A name and a whole word that only end like it.
            ("강수정.hwp", "강수정"),
            ("독서록최종.hwp", "독서록최종"),
            ("최종.hwp", "최종"),
            ("(15).hwp", "(15)"),
            ("15. 김하늘", "15. 김하늘"),
            ("15.김하늘", "15.김하늘"),
            ("독서감상문(김하늘).hwp", "독서감상문(김하늘)"),
            (".hwp", ".hwp"),
            ("___", ""),
            ("", ""),
        ] {
            let got = left(name);
            // A file without a stem is called like an ending.
            let expected = if name == ".hwp" { ".hwp" } else { expected };
            assert_eq!(got, expected, "{name}");
        }
    }

    #[test]
    fn every_sign_has_one_place_in_both_writings() {
        let seen = Seen::new("  Nguyễn\u{3000}\u{3000}Văn—An ㆍ Đỗ\u{301}\u{301}");
        assert_eq!(seen.shown.len(), seen.text.len());
        let text: String = seen.text.iter().collect();
        assert_eq!(text, "nguyen van-an \u{b7} do");
    }

    #[test]
    fn a_name_has_its_gaps_where_its_words_end() {
        let (letters, breaks) = letters("O'Neill Jane-Mary");
        assert_eq!(letters.iter().collect::<String>(), "oneilljanemary");
        let gaps: Vec<usize> = (0..breaks.len()).filter(|at| breaks[*at]).collect();
        assert_eq!(gaps, [1, 6, 10]);
        assert_eq!(super::letters("김하늘A").1, [false, false, false, true]);
    }
}
