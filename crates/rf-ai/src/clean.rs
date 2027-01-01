//! The letters of an answer, and of what goes out: what nobody sees is not sent, not shown, not proposed as
//! a name, and not copied or saved.

use unicode_properties::{GeneralCategory, UnicodeEmoji, UnicodeGeneralCategory};

/// Joins two letters or two pictures into one.
const JOINER: char = '\u{200D}';
/// Keeps two letters apart.
const NON_JOINER: char = '\u{200C}';
/// Behind a picture: it is shown as a letter, or as a picture.
const AS_LETTER: char = '\u{FE0E}';
const AS_PICTURE: char = '\u{FE0F}';
/// Makes the picture of a key of the letter before it.
const KEY: char = '\u{20E3}';

/// Whether nobody sees `letter`, or nobody can say what it is: controls, marks that hide or turn the text
/// around them, ends of lines and paragraphs, and letters of private use or of no use yet.
fn is_unseen(letter: char) -> bool {
    matches!(
        letter.general_category(),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
            | GeneralCategory::PrivateUse
            | GeneralCategory::Surrogate
            | GeneralCategory::Unassigned
    ) || is_unseen_mark(letter)
}

/// Whether `letter` is a mark by its category, as an accent is, and not seen: a sign of variation, one that
/// keeps marks apart, or a vowel of Khmer that is not written. There are 256 signs of variation that do
/// nothing to most letters, so any bytes can be written with them behind one letter that is seen.
fn is_unseen_mark(letter: char) -> bool {
    matches!(
        u32::from(letter),
        0x034F
            | 0x17B4..=0x17B5
            | 0x180B..=0x180D
            | 0x180F
            | 0xFE00..=0xFE0F
            | 0xE0100..=0xE01EF
    )
}

/// Whether `letter` is a letter of Hangul by its category, and blank: two fillers for old syllables, the
/// filler of older encodings, and its narrow twin.
fn is_filler(letter: char) -> bool {
    matches!(u32::from(letter), 0x115F | 0x1160 | 0x3164 | 0xFFA0)
}

/// `stem` as the new name in the place of `old`, or `None` when it must not be proposed: a letter in it is
/// not seen, it is hidden or the way to another folder by its dot, or a blank or a dot at its end would be
/// lost on some disks.
pub fn clean_name(stem: &str, old: &str) -> Option<String> {
    let joiners = [JOINER, NON_JOINER];
    let rest = stem.replace(joiners, "");
    let is_good = !rest.is_empty()
        && !stem.starts_with('.')
        && !stem.ends_with('.')
        && stem.trim().len() == stem.len()
        && joiners
            .into_iter()
            .all(|joiner| old.contains(joiner) || !stem.contains(joiner))
        && is_line(&rest)
        && !rest.contains(is_filler);
    is_good.then(|| stem.to_owned())
}

/// `text` without the letters that nobody sees, but with its lines, its tabs and what belongs to a picture:
/// the joiners that make one of several, and the sign that says to show it as one. What is shown, copied and
/// saved is this, so that the three are the same.
pub fn clean_text(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        let stays = match letter {
            '\n' | '\t' => true,
            JOINER => {
                clean.chars().next_back().is_some_and(ends_a_picture)
                    && letters.peek().copied().is_some_and(is_picture)
            }
            AS_LETTER | AS_PICTURE => clean.chars().next_back().is_some_and(|before| {
                is_picture(before) || (before.is_emoji_char() && letters.peek() == Some(&KEY))
            }),
            _ => !is_unseen(letter),
        };
        if stays {
            clean.push(letter);
        }
    }
    clean
}

/// Whether `text` fits into a field of one line, and all of it is seen there.
pub(crate) fn is_line(text: &str) -> bool {
    !text.contains(['\n', '\t']) && clean_text(text) == text
}

/// An emoji. The digits are ones too by the tables, as they are in the pictures of keys.
fn is_picture(letter: char) -> bool {
    !letter.is_ascii() && letter.is_emoji_char()
}

/// An emoji, or the mark behind it that says to show it as a picture.
fn ends_a_picture(letter: char) -> bool {
    letter == AS_PICTURE || is_picture(letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_letters_nobody_sees_are_refused() {
        for bad in [
            "a\u{202e}fdp", // turns what follows around
            "a\u{200b}b",   // no width
            "a\u{feff}b",   // the mark of the byte order
            "a\u{ad}b",     // a hyphen that hides
            "a\u{2028}b",   // a line
            "a\u{2029}b",   // a paragraph
            "a\u{e000}b",   // private use
            "a\u{e0041}b",  // a tag
            "a\u{378}b",    // no letter yet
            "a\u{ffff}b",   // never a letter
            "a\nb",
            "a\tb",
            "a\0b",
            "a\u{7f}b",
            "a\u{85}b",
            "a\u{3164}b", // a letter of Hangul that is blank
            "a\u{ffa0}b",
            "a\u{115f}b",
            "보고서\u{e0100}", // a sign of variation, behind which the name looks as it did
            "a\u{fe0f}b",
            "a\u{34f}b",
            "a\u{17b4}b",
            "a\u{180b}b",
            "a\u{180f}b",
            "1\u{fe0f}",
            "❤\u{e0100}",
            "❤\u{fe0f}\u{fe0f}",
            ".a",
            "..",
            "a.",
            "a ",
            " a",
            "a\u{3000}",
            "\u{a0}a",
            "",
        ] {
            assert_eq!(clean_name(bad, "old"), None, "{bad:?}");
        }
        for good in [
            "가정통신문 3월",
            "2027-01-01 report.final",
            "학부모 총회 (안내)",
            "café",
            "😀 ❤\u{fe0f} 🇰🇷",
            "☎\u{fe0e} 1\u{fe0f}\u{20e3} #\u{fe0f}\u{20e3}",
            "a'b&c#d",
        ] {
            assert_eq!(clean_name(good, "old").as_deref(), Some(good));
        }
        // What is in no name of a file of Windows is the disk's to refuse, as for a typed name.
        assert_eq!(clean_name("a?b", "old").as_deref(), Some("a?b"));
    }

    #[test]
    fn a_joiner_stays_only_where_the_old_name_had_it() {
        let family = "👩\u{200d}🚀";
        assert_eq!(clean_name(family, "old"), None);
        assert_eq!(clean_name(family, family).as_deref(), Some(family));
        assert_eq!(clean_name("می\u{200c}خ", "\u{200d}"), None);
        assert!(clean_name("می\u{200c}خ", "a\u{200c}").is_some());
        // Alone it is a name that nobody sees.
        assert_eq!(clean_name("\u{200d}", family), None);
    }

    #[test]
    fn a_text_keeps_its_lines_and_loses_the_rest() {
        assert_eq!(
            clean_text("첫 줄\r\n\t둘째\u{202e} 줄\u{200b}\n\0끝\u{1b}[31m\u{e0041}\u{feff}"),
            "첫 줄\n\t둘째 줄\n끝[31m"
        );
        let plain = "가나다 abc 123 \u{3000}—😀❤\u{fe0f}🇰🇷\n";
        assert_eq!(clean_text(plain), plain);
    }

    /// They are marks by their category, as an accent is, and nobody sees them.
    #[test]
    fn signs_of_variation_stay_only_in_a_picture() {
        for unseen in [
            '\u{34f}',
            '\u{17b4}',
            '\u{17b5}',
            '\u{180b}',
            '\u{180d}',
            '\u{180f}',
            '\u{fe00}',
            '\u{fe0e}',
            '\u{fe0f}',
            '\u{e0100}',
            '\u{e01ef}',
        ] {
            assert_eq!(clean_text(&format!("가{unseen}나{unseen}")), "가나");
            assert_eq!(clean_text(&format!("1{unseen}2")), "12");
        }
        for picture in [
            "❤\u{fe0f}",
            "❤\u{fe0e}",
            "1\u{fe0f}\u{20e3}",
            "👁\u{fe0f}\u{200d}🗨\u{fe0f}",
        ] {
            assert_eq!(clean_text(picture), picture);
        }
        assert_eq!(clean_text("❤\u{fe0f}\u{fe0e}\u{fe01}"), "❤\u{fe0f}");
        // What is seen over and under a letter stays.
        assert_eq!(
            clean_text("e\u{301}क\u{93f}ก\u{e49}"),
            "e\u{301}क\u{93f}ก\u{e49}"
        );
    }

    #[test]
    fn a_joiner_between_two_pictures_stays() {
        for one in [
            "👩\u{200d}🚀",
            "👩🏽\u{200d}🚀",
            "❤\u{fe0f}\u{200d}🔥",
            "👩\u{200d}👩\u{200d}👧",
        ] {
            assert_eq!(clean_text(one), one);
        }
        assert_eq!(clean_text("a\u{200d}b"), "ab");
        assert_eq!(clean_text("1\u{200d}2"), "12");
        assert_eq!(clean_text("👩\u{200d}"), "👩");
        assert_eq!(clean_text("👩\u{200d}a"), "👩a");
        assert_eq!(clean_text("👩\u{200d}\u{200d}🚀"), "👩\u{200d}🚀");
        assert_eq!(clean_text("\u{200d}🚀"), "🚀");
    }
}
