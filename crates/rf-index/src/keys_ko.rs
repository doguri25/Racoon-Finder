//! The Korean keyboard (two-set): what the keys of an English word type on it ([`as_korean`]), and the
//! syllable that an input method is still putting together.
//!
//! A syllable is a first consonant, a vowel and maybe a last consonant, and Unicode has all of them in that
//! order: 19 times 21 times 28. The numbers here are their places in it.

/// The first of the syllables, and how many there are of one first consonant and of one vowel with it.
const SYLLABLES: u32 = 0xac00;
const OF_VOWEL: u8 = 28;
const VOWELS: u8 = 21;
const COUNT: u32 = 11_172;

/// The keys of the first consonants, in their order.
const CONSONANT_KEYS: &str = "rRseEfaqQtTdwWczxvg";
/// The keys of the vowels, in their order; a `-` for one that takes two keys.
const VOWEL_KEYS: &str = "koiOjpuPh---yn---bm-l";

/// The vowels that two keys make: the first, the second and both together.
const TWO_VOWELS: [(u8, u8, u8); 7] = [
    (8, 0, 9),
    (8, 1, 10),
    (8, 20, 11),
    (13, 4, 14),
    (13, 5, 15),
    (13, 20, 16),
    (18, 20, 19),
];

/// The last consonant that each first one is, in their order; 0 for one that is never the last.
const LAST: [u8; 19] = [
    1, 2, 4, 7, 0, 8, 16, 17, 0, 19, 20, 21, 22, 0, 23, 24, 25, 26, 27,
];

/// The last consonants that are two: the last consonant before, the first consonant that is added, and both
/// together.
const TWO_LAST: [(u8, u8, u8); 11] = [
    (1, 9, 3),
    (4, 12, 5),
    (4, 18, 6),
    (8, 0, 9),
    (8, 6, 10),
    (8, 7, 11),
    (8, 9, 12),
    (8, 16, 13),
    (8, 17, 14),
    (8, 18, 15),
    (17, 9, 18),
];

/// What is being put together, by the places of the letters.
#[derive(Clone, Copy, Default)]
enum Making {
    #[default]
    Nothing,
    First(u8),
    Open(u8, u8),
    /// The last consonants are kept as the first ones that they become when a vowel follows.
    Closed(u8, u8, u8),
    ClosedByTwo(u8, u8, u8, u8),
}

/// What the keys that type `text` on an English keyboard type on a Korean one. Other signs than letters
/// stay as they are. `None` if the letters do not make whole syllables, or if there are none.
pub fn as_korean(text: &str) -> Option<String> {
    let mut made = String::new();
    let mut making = Making::Nothing;
    for sign in text.chars() {
        if !sign.is_ascii_alphabetic() {
            finish(making, &mut made)?;
            making = Making::Nothing;
            made.push(sign);
            continue;
        }
        making = match (place(CONSONANT_KEYS, sign), place(VOWEL_KEYS, sign)) {
            (Some(consonant), _) => with_consonant(making, consonant, &mut made)?,
            (None, Some(vowel)) => with_vowel(making, vowel, &mut made)?,
            (None, None) => return None,
        };
    }
    finish(making, &mut made)?;
    // Without a letter in it, nothing was typed on another keyboard.
    text.contains(|sign: char| sign.is_ascii_alphabetic())
        .then_some(made)
}

/// The place of the key among `keys`. A capital counts as the small letter unless it types something else.
fn place(keys: &str, key: char) -> Option<u8> {
    let find = |key: char| keys.find(key);
    let at = find(key).or_else(|| {
        let other = [CONSONANT_KEYS, VOWEL_KEYS];
        let is_own = other.iter().any(|keys| keys.contains(key));
        if is_own {
            None
        } else {
            find(key.to_ascii_lowercase())
        }
    })?;
    u8::try_from(at).ok()
}

fn with_consonant(making: Making, added: u8, made: &mut String) -> Option<Making> {
    let is_last = LAST[usize::from(added)] != 0;
    Some(match making {
        Making::Nothing => Making::First(added),
        Making::First(_) => return None,
        Making::Open(first, vowel) if is_last => Making::Closed(first, vowel, added),
        Making::Closed(first, vowel, last)
            if two(&TWO_LAST, LAST[usize::from(last)], added).is_some() =>
        {
            Making::ClosedByTwo(first, vowel, last, added)
        }
        whole => {
            finish(whole, made)?;
            Making::First(added)
        }
    })
}

fn with_vowel(making: Making, added: u8, made: &mut String) -> Option<Making> {
    Some(match making {
        Making::Nothing => return None,
        Making::First(first) => Making::Open(first, added),
        Making::Open(first, vowel) => Making::Open(first, two(&TWO_VOWELS, vowel, added)?),
        // The last consonant was the first one of the next syllable.
        Making::Closed(first, vowel, next) => {
            finish(Making::Open(first, vowel), made)?;
            Making::Open(next, added)
        }
        Making::ClosedByTwo(first, vowel, last, next) => {
            finish(Making::Closed(first, vowel, last), made)?;
            Making::Open(next, added)
        }
    })
}

fn two(table: &[(u8, u8, u8)], before: u8, added: u8) -> Option<u8> {
    table
        .iter()
        .find(|(one, other, _)| (*one, *other) == (before, added))
        .map(|(_, _, both)| *both)
}

/// Adds the syllable that is done to `made`. `None` if it is no whole one.
fn finish(making: Making, made: &mut String) -> Option<()> {
    let (first, vowel, last) = match making {
        Making::Nothing => return Some(()),
        Making::First(_) => return None,
        Making::Open(first, vowel) => (first, vowel, 0),
        Making::Closed(first, vowel, last) => (first, vowel, LAST[usize::from(last)]),
        Making::ClosedByTwo(first, vowel, last, next) => {
            let both = two(&TWO_LAST, LAST[usize::from(last)], next)?;
            (first, vowel, both)
        }
    };
    let place = (u32::from(first) * u32::from(VOWELS) + u32::from(vowel)) * u32::from(OF_VOWEL);
    made.push(char::from_u32(SYLLABLES + place + u32::from(last))?);
    Some(())
}

/// The syllable `letter` without the last consonant that the next vowel would take away from it: of two
/// the second. `None` if it has none, or is no syllable.
pub(crate) fn without_last(letter: char) -> Option<char> {
    let place = u32::from(letter)
        .checked_sub(SYLLABLES)
        .filter(|place| *place < COUNT)?;
    let last = place % u32::from(OF_VOWEL);
    if last == 0 {
        return None;
    }
    let stays = TWO_LAST
        .iter()
        .find(|(_, _, both)| u32::from(*both) == last)
        .map_or(0, |(one, _, _)| u32::from(*one));
    char::from_u32(SYLLABLES + place - last + stays)
}

/// Whether `letter` is a consonant or a vowel by itself, as an input method shows one that has no syllable
/// yet.
pub(crate) fn is_lone(letter: char) -> bool {
    matches!(letter, '\u{3131}'..='\u{318e}' | '\u{1100}'..='\u{11ff}')
}
