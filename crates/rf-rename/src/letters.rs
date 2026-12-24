//! Letters as they show: one that is written with several characters (an emoji of a family, a letter
//! with its marks) is one.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

use crate::rule::Letters;

/// Where letter number `at` of `text` begins, the first being 0, or its end when it has fewer.
pub(crate) fn nth(text: &str, at: u32) -> usize {
    let at = usize::try_from(at).unwrap_or(usize::MAX);
    if text.is_ascii() && !text.contains('\r') {
        return at.min(text.len());
    }
    text.grapheme_indices(true)
        .nth(at)
        .map_or(text.len(), |(start, _)| start)
}

/// [`nth`], counted from the end of `text`: 0 is its end.
pub(crate) fn nth_back(text: &str, at: u32) -> usize {
    let Some(before) = at.checked_sub(1) else {
        return text.len();
    };
    text.grapheme_indices(true)
        .rev()
        .nth(usize::try_from(before).unwrap_or(usize::MAX))
        .map_or(0, |(start, _)| start)
}

/// `text` with its letters written as `to` says.
pub(crate) fn written(text: &str, to: Letters) -> String {
    match to {
        Letters::Lower => text.to_lowercase(),
        Letters::Upper => text.to_uppercase(),
        Letters::Title => capital(text, true),
        Letters::Sentence => capital(text, false),
    }
}

/// `text` in small letters, with a large one at its start, or at the start of each of its words.
fn capital(text: &str, each_word: bool) -> String {
    let small = text.to_lowercase();
    let mut out = String::with_capacity(small.len());
    let mut within = false;
    let mut letters = small.chars().peekable();
    while let Some(letter) = letters.next() {
        let of_a_word = letter.is_alphanumeric();
        if of_a_word && !within {
            out.extend(letter.to_uppercase());
        } else {
            out.push(letter);
        }
        // `don't` is one word, and the marks after a letter are its own.
        let goes_on = matches!(letter, '\'' | '\u{2019}')
            && letters.peek().is_some_and(|next| next.is_alphanumeric());
        let mark = !letter.is_ascii() && !of_a_word && is_mark(letter);
        within = of_a_word || (within && (!each_word || goes_on || mark));
    }
    out
}

/// Whether `letter` is a mark that belongs to the letter before it.
fn is_mark(letter: char) -> bool {
    let mut both = String::from("a");
    both.push(letter);
    both.graphemes(true).count() == 1
}

/// The part of `old` that `new` has not, and the part of `new` in its place: all between the letters
/// that both begin with and those that both end with.
pub fn changed(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let same = |(one, other): &(&str, &str)| one == other;
    let ahead = old.graphemes(true).zip(new.graphemes(true));
    let start: usize = ahead.take_while(same).map(|(one, _)| one.len()).sum();
    let (old_rest, new_rest) = (&old[start..], &new[start..]);
    let behind = old_rest
        .graphemes(true)
        .rev()
        .zip(new_rest.graphemes(true).rev());
    let end: usize = behind.take_while(same).map(|(one, _)| one.len()).sum();
    (start..old.len() - end, start..new.len() - end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILY: &str = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";

    #[test]
    fn letters_are_counted_as_they_show() {
        let text = format!("a{FAMILY}b");
        assert_eq!(nth(&text, 0), 0);
        assert_eq!(nth(&text, 2), 1 + FAMILY.len());
        assert_eq!(nth(&text, 9), text.len());
        assert_eq!(nth_back(&text, 0), text.len());
        assert_eq!(nth_back(&text, 2), 1);
        assert_eq!(nth_back(&text, 9), 0);
        assert_eq!(nth("abc", 2), 2);
        assert_eq!(nth("abc", 7), 3);
    }

    #[test]
    fn words_begin_large() {
        let title = |text| written(text, Letters::Title);
        assert_eq!(title("hello wORLD"), "Hello World");
        assert_eq!(title("don't stop-now 3rd"), "Don't Stop-Now 3rd");
        assert_eq!(title("e\u{301}te\u{301} noir"), "E\u{301}te\u{301} Noir");
        let sentence = |text| written(text, Letters::Sentence);
        assert_eq!(sentence("_hello wORLD. again"), "_Hello world. again");
        assert_eq!(sentence("3 BLIND mice"), "3 blind mice");
        assert_eq!(written("ΟΔΟΣ", Letters::Lower), "οδος");
    }

    #[test]
    fn what_changed_is_what_is_not_at_both_ends() {
        let parts = |old: &str, new: &str| {
            let (was, is) = changed(old, new);
            (old[was].to_owned(), new[is].to_owned())
        };
        let of = |was: &str, is: &str| (was.to_owned(), is.to_owned());
        assert_eq!(parts("IMG_1.jpg", "여름_1.jpg"), of("IMG", "여름"));
        assert_eq!(parts("a.txt", "a.txt"), of("", ""));
        assert_eq!(parts("aa", "aaa"), of("", "a"));
        assert_eq!(parts("", "a"), of("", "a"));
        assert_eq!(
            parts(FAMILY, "\u{1f468}\u{200d}\u{1f469}"),
            of(FAMILY, "\u{1f468}\u{200d}\u{1f469}")
        );
    }
}
