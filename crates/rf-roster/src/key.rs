//! Names as they are compared and as they are shown. The same name comes with its letters split (from a
//! Mac), with the wide digits of an input method, with spaces that fill a cell of a form, and with
//! characters that nobody sees.

use unicode_normalization::UnicodeNormalization as _;

use crate::words::WORDS;

/// What two writings of a name have in common: joined letters, ASCII digits and letters in place of the
/// wide ones, no white space, nothing of zero width, and small letters.
pub fn key(name: &str) -> String {
    if is_plain(name) {
        let seen = name
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control());
        return seen.map(|c| c.to_ascii_lowercase()).collect();
    }
    // What nobody sees goes first: letters are joined across it.
    let seen = name
        .chars()
        .filter(|c| !c.is_whitespace() && !is_unseen(*c));
    let joined: String = seen.map(narrow).nfc().collect();
    joined.chars().flat_map(char::to_lowercase).nfc().collect()
}

/// `name` as a list shows it: one space between its words, and none in a Korean name that was spread out
/// to fill a cell (`김 하늘`, `이   솔`). In a name from abroad the spaces belong to it.
pub fn shown(name: &str) -> String {
    let tidy = tidy(name);
    let words: Vec<&str> = tidy.split_whitespace().collect();
    words.join(if is_spread(&words) { "" } else { " " })
}

/// Whether `words` are the parts of one Korean name. `하늘 존 스미스` is written in the same letters, so
/// it goes by what stands first: syllables that stand alone, or a family name and a given name of two
/// syllables at the most. `존 스미스` and `김 하늘솔` look alike and keep their space, which counts in no
/// comparison.
fn is_spread(words: &[&str]) -> bool {
    let syllables = |word: &str| word.chars().count();
    words.iter().all(|word| is_hangul(word))
        && match words {
            [family, given] => is_family(family) && syllables(given) <= 2,
            _ => words.iter().all(|word| syllables(word) == 1),
        }
}

/// Whether `word` can be a Korean family name that stands by itself.
pub(crate) fn is_family(word: &str) -> bool {
    let mut syllables = word.chars();
    let is_one = syllables.next().is_some_and(is_syllable) && syllables.next().is_none();
    is_one || WORDS.family.contains(word)
}

/// The name without the mark behind it that tells two of one name apart (`김하늘A`, `김하늘2`); `None`
/// when it has none.
pub(crate) fn unmarked(name: &str) -> Option<&str> {
    let bare = name.trim_end_matches(|c: char| c.is_ascii_alphanumeric());
    let mark = name.strip_prefix(bare)?;
    let bare = bare.trim_end();
    let is_mark = match mark.len() {
        1 => true,
        2 => mark.bytes().all(|byte| byte.is_ascii_digit()),
        _ => false,
    };
    (is_mark && is_hangul(bare) && bare.chars().count() > 1).then_some(bare)
}

/// `text` as it was meant: letters joined, wide signs as narrow ones, nothing that nobody sees, each line
/// end as `\n` and every other white space as a space, with none of it at both ends.
pub(crate) fn tidy(text: &str) -> String {
    let mut before = None;
    let seen = text.chars().filter_map(|c| {
        let last = before.replace(c);
        match c {
            '\n' if last == Some('\r') => None,
            '\n' | '\r' => Some('\n'),
            _ if c.is_whitespace() => Some(' '),
            _ if is_unseen(c) => None,
            _ => Some(narrow(c)),
        }
    });
    let tidy: String = if is_plain(text) {
        seen.collect()
    } else {
        seen.nfc().collect()
    };
    tidy.trim().to_owned()
}

/// Whether `text` has only letters that are joined as they are, as nearly all lists do.
fn is_plain(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii() || is_syllable(c))
}

/// Whether `text` is of whole Hangul syllables alone.
pub(crate) fn is_hangul(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_syllable)
}

pub(crate) fn is_syllable(c: char) -> bool {
    matches!(c, '\u{AC00}'..='\u{D7A3}')
}

/// Whether `c` is a letter. To ask for a syllable first is ten times as fast in a Korean text.
pub(crate) fn is_letter(c: char) -> bool {
    is_syllable(c) || c.is_alphabetic()
}

/// Whether `c` is a letter or a number.
pub(crate) fn is_letter_or_number(c: char) -> bool {
    is_syllable(c) || c.is_alphanumeric()
}

/// Whether the syllable `c` ends with a consonant.
pub(crate) fn has_final(c: char) -> bool {
    final_of(c).is_some_and(|last| last > 0)
}

/// Which consonant the syllable `c` ends with, counted as Unicode does, and zero for none; `None` when `c`
/// is no syllable.
pub(crate) fn final_of(c: char) -> Option<u32> {
    is_syllable(c).then(|| (u32::from(c) - 0xAC00) % 28)
}

/// The ASCII character that `c` is the wide form of, or `c`.
pub(crate) fn narrow(c: char) -> char {
    match u32::from(c) {
        wide @ 0xFF01..=0xFF5E => char::from_u32(wide - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// Whether `c` takes no room, or is a letter in name only: signs of direction, joiners, variants, fillers
/// and controls. Numbers, as some of them are in the blocks of the Hangul letters.
pub(crate) fn is_unseen(c: char) -> bool {
    c.is_control()
        || matches!(
            u32::from(c),
            0xAD | 0x34F
                | 0x61C
                | 0x115F..=0x1160
                | 0x17B4..=0x17B5
                | 0x180B..=0x180F
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2060..=0x206F
                | 0x3164
                | 0xFE00..=0xFE0F
                | 0xFEFF
                | 0xFFA0
                | 0xFFF9..=0xFFFB
                | 0xE0000..=0xE0FFF
        )
}
