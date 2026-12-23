//! The words of tags, as a line of the screen can show them.

use encoding_rs::{EUC_KR, UTF_8, UTF_16LE, WINDOWS_1252};

/// The longest text that is taken from a tag, in letters.
const LONGEST_TEXT: usize = 300;

/// `text` as one line: without what breaks a line or turns the order of its letters, and without
/// what is left of it then when nothing is.
pub(super) fn line(text: &str) -> Option<String> {
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{61c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let mut line = String::new();
    let mut letters = 0;
    // No more is looked at than could be shown, however long it is.
    for c in text.chars().take(LONGEST_TEXT * 8) {
        let gap = c.is_control() || c.is_whitespace();
        if turns(c) || (gap && (line.is_empty() || line.ends_with(' '))) {
            continue;
        }
        if letters == LONGEST_TEXT {
            break;
        }
        line.push(if gap { ' ' } else { c });
        letters += 1;
    }
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// The text of a tag that does not say how its letters are kept: as every newer program does, or as
/// those of a Korean PC did, or those of the west.
pub(super) fn of_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    if let Some(text) = UTF_8.decode_without_bom_handling_and_without_replacement(bytes) {
        return text.into_owned();
    }
    let korean = EUC_KR.decode_without_bom_handling_and_without_replacement(bytes);
    match korean {
        Some(text) if is_korean(bytes) => text.into_owned(),
        _ => WINDOWS_1252
            .decode_without_bom_handling(bytes)
            .0
            .into_owned(),
    }
}

/// Whether the letters past ASCII in `bytes` are Korean ones, and not those of the west, which can
/// be read as Korean too: `Ä` and the `r` after it are the two halves of a rare syllable. The common
/// ones have two halves past ASCII, as few words of the west do.
fn is_korean(bytes: &[u8]) -> bool {
    let (mut common, mut rare) = (0, 0);
    let mut rest = bytes;
    while let [first, second, after @ ..] = rest {
        rest = &rest[1..];
        if *first >= 0x80 {
            rest = after;
            match second {
                0xa1.. if (0xb0..=0xc8).contains(first) => common += 1,
                0xa1.. => {}
                _ => rare += 1,
            }
        }
    }
    common > rare
}

/// `text` as it was meant when each of its letters is a byte of another way to keep them: old
/// programs said "Latin-1" of whatever their PC wrote.
pub(super) fn of_latin(text: &str) -> String {
    let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c).ok()).collect();
    match bytes {
        Some(bytes) if !bytes.is_ascii() => of_bytes(&bytes),
        _ => text.to_owned(),
    }
}

/// The text of two bytes a letter, the smaller first, up to its end.
pub(super) fn of_wide(bytes: &[u8]) -> String {
    let end = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .position(|letter| *letter == [0, 0]);
    let bytes = &bytes[..end.map_or(bytes.len(), |end| end * 2)];
    UTF_16LE.decode_without_bom_handling(bytes).0.into_owned()
}

/// The year in a date (`2024-05-01`, `2024`).
pub(super) fn year(date: &str) -> Option<u16> {
    let digits = date.split(|c: char| !c.is_ascii_digit());
    digits
        .filter(|part| part.len() == 4 || part.len() == 8)
        .find_map(|part| part[..4].parse().ok())
}

/// The place in the album (`3`, `3/12`).
pub(super) fn track(text: &str) -> Option<u32> {
    text.split('/').next()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_that_would_break_a_line_go() {
        assert_eq!(
            line(" 봄날\r\n\t밤 \u{202e}a\u{0}").as_deref(),
            Some("봄날 밤 a")
        );
        assert_eq!(line(" \u{200f}\n"), None);
        assert_eq!(line(""), None);
        let long = line(&"가".repeat(10_000)).expect("a text");
        assert_eq!(long.chars().count(), LONGEST_TEXT);
    }

    #[test]
    fn korean_that_is_said_to_be_of_the_west_is_korean() {
        for korean in [
            "봄날",
            "김광석 - 서른 즈음에",
            "똠방각하",
            "BTS (방탄소년단)",
            "가",
        ] {
            let (bytes, _, lost) = EUC_KR.encode(korean);
            assert!(!lost);
            assert_eq!(of_bytes(&bytes), korean);
            let latin: String = bytes.iter().map(|byte| char::from(*byte)).collect();
            assert_eq!(of_latin(&latin), korean);
        }
    }

    #[test]
    fn letters_of_the_west_stay() {
        for western in [
            "Beyoncé",
            "Björk",
            "Die Ärzte",
            "Motörhead",
            "Sigur Rós",
            "Ágætis byrjun",
            "Édith Piaf – L’Accordéoniste",
            "Für Elise",
            "Müßiggang",
            "Dvořák",
            "Plain",
            "日本",
        ] {
            assert_eq!(of_latin(western), western);
            let (bytes, _, lost) = WINDOWS_1252.encode(western);
            if !lost {
                assert_eq!(of_bytes(&bytes), western);
            }
        }
        // Newer programs keep it as everyone does, and some of them still call it Latin-1.
        let latin: String = "봄날 é".bytes().map(char::from).collect();
        assert_eq!(of_latin(&latin), "봄날 é");
    }

    #[test]
    fn a_date_has_a_year_and_a_number_a_place() {
        assert_eq!(year("2024-05-01"), Some(2024));
        assert_eq!(year("20240501"), Some(2024));
        assert_eq!(year("5/1/1999 10:00"), Some(1999));
        assert_eq!(year("99"), None);
        assert_eq!(track("3/12"), Some(3));
        assert_eq!(track(" 07"), Some(7));
        assert_eq!(track("A"), None);
    }
}
