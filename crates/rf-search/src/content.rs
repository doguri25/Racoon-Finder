//! Finding text in files (FIND-02), whatever encoding they are in (I18N-07).
//!
//! A file is read in blocks, decoded, and matched line by line. Its encoding is told by its byte
//! order mark, or else by the first block that has more than ASCII in it. A file that is no text
//! (a NUL where text has none) is given up at once.

use std::fmt::Write as _;
use std::io::{self, Read};
use std::ops::Range;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::{Encoding, UTF_8};
use rf_vfs::CancelToken;

use crate::pattern::{MAX_PATTERN_CHARS, PATTERN_SIZE_LIMIT, PatternError};

/// How many bytes are read, decoded and matched at a time.
const BLOCK: usize = 64 * 1024;
/// The longest line held whole, in bytes of UTF-8. A longer one is matched in parts that overlap
/// by [`OVERLAP`], so that no line takes the memory of its length.
const MAX_LINE: usize = 1024 * 1024;
/// Fewer bytes than these do not tell an encoding while more follow.
const WAITING: usize = 256;
/// How much of a part of a longer line is matched again with the next one.
const OVERLAP: usize = 4 * 1024;

/// The encoding of text that starts with `bytes`, and how many of them are its byte order mark:
/// the one the mark names, or else what `chardetng` guesses (UTF-8, EUC-KR, `Shift_JIS`,
/// `windows-1252` …); `whole` when nothing follows them. `None` for bytes that are no text: they
/// have a NUL, and no mark (UTF-16 without one is not told; it is rare).
pub fn text_encoding(bytes: &[u8], whole: bool) -> Option<(&'static Encoding, usize)> {
    if let Some(marked) = Encoding::for_bom(bytes) {
        return Some(marked);
    }
    unmarked_encoding(bytes, whole).map(|encoding| (encoding, 0))
}

/// The encoding of text with no byte order mark that has `bytes` in it, and nothing after them
/// when `whole`; `None` for bytes that are no text.
pub fn unmarked_encoding(bytes: &[u8], whole: bool) -> Option<&'static Encoding> {
    if bytes.contains(&0) {
        return None;
    }
    // UTF-8 that ends within a letter, as a log that was cut off does, is UTF-8 all the same. A
    // single letter would tell nothing: `é` at the end of an old text is a byte of that kind.
    let is_cut = std::str::from_utf8(bytes).is_err_and(|error| {
        error.error_len().is_none() && !bytes[..error.valid_up_to()].is_ascii()
    });
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(bytes, whole && !is_cut);
    Some(detector.guess(None, Utf8Detection::Allow))
}

/// What [`ContentPattern::found_in`] tells of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Yes,
    No,
    /// The file is no text.
    NotText,
}

/// A text or a regular expression that a file is searched for, line by line, ignoring case or
/// not. `^` and `$` stand for the ends of a line, and nothing matches across a line break.
#[derive(Clone, Debug)]
pub struct ContentPattern {
    regex: regex::Regex,
    /// What it is among the bytes of a file, when it was made for those.
    bytes: Option<regex::bytes::Regex>,
}

impl PartialEq for ContentPattern {
    fn eq(&self, other: &ContentPattern) -> bool {
        // The flags are written into the text.
        let bytes = |pattern: &ContentPattern| {
            let bytes = pattern.bytes.as_ref();
            bytes.map(|bytes| bytes.as_str().to_owned())
        };
        self.regex.as_str() == other.regex.as_str() && bytes(self) == bytes(other)
    }
}

impl Eq for ContentPattern {}

fn refused(error: &regex::Error) -> PatternError {
    match error {
        regex::Error::CompiledTooBig(_) => PatternError::TooComplex,
        _ => PatternError::Invalid,
    }
}

/// The bytes that `text` writes with two digits each, with blanks between them or without.
fn written_bytes(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .filter(|letter| !letter.is_whitespace())
        .map(|letter| u8::try_from(letter.to_digit(16)?).ok())
        .collect();
    let pairs = digits.filter(|digits| digits.len().is_multiple_of(2))?;
    Some(pairs.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect())
}

impl ContentPattern {
    /// The pattern of `text`, a regular expression when `regex` and itself when not; `Ok(None)`
    /// for an empty one.
    pub fn new(
        text: &str,
        regex: bool,
        ignore_case: bool,
    ) -> Result<Option<ContentPattern>, PatternError> {
        if text.is_empty() {
            return Ok(None);
        }
        if text.chars().count() > MAX_PATTERN_CHARS {
            return Err(PatternError::TooLong);
        }
        let body = if regex {
            text.to_owned()
        } else {
            regex::escape(text)
        };
        // `R`: the `\r` of a Windows line break ends a line too.
        let flags = if ignore_case { "(?imR)" } else { "(?mR)" };
        let regex = regex::RegexBuilder::new(&format!("{flags}{body}"))
            .size_limit(PATTERN_SIZE_LIMIT)
            .dfa_size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| refused(&error))?;
        Ok(Some(ContentPattern { regex, bytes: None }))
    }

    /// The pattern of `text` for the bytes of a file, whatever they are: its letters in UTF-8, and
    /// the bytes it writes in hexadecimal (`ff d8`), when it does. A regular expression means bytes
    /// by `\xff` and by `.`, unless it has letters outside ASCII: then it means letters by them.
    pub fn of_bytes(
        text: &str,
        regex: bool,
        ignore_case: bool,
    ) -> Result<Option<ContentPattern>, PatternError> {
        let Some(pattern) = ContentPattern::new(text, regex, ignore_case)? else {
            return Ok(None);
        };
        let body = if regex && text.is_ascii() {
            format!("(?-u:{text})")
        } else if regex {
            text.to_owned()
        } else {
            let written = written_bytes(text).unwrap_or_default();
            let bytes = written.iter().fold(String::new(), |mut all, byte| {
                let _ = write!(all, r"\x{byte:02x}");
                all
            });
            let letters = regex::escape(text);
            if bytes.is_empty() {
                letters
            } else {
                format!("(?-iu:{bytes})|{letters}")
            }
        };
        let bytes = regex::bytes::RegexBuilder::new(&body)
            .case_insensitive(ignore_case)
            .size_limit(PATTERN_SIZE_LIMIT)
            .dfa_size_limit(PATTERN_SIZE_LIMIT)
            .build()
            .map_err(|error| refused(&error))?;
        Ok(Some(ContentPattern {
            bytes: Some(bytes),
            ..pattern
        }))
    }

    /// Where `bytes` match, from the one at `from` on: those before it only tell what stands beside
    /// it (`^`, `\b`). None for a pattern that is not [`of_bytes`](Self::of_bytes); `None` once
    /// `cancel` has stopped it.
    pub fn places_in_bytes(
        &self,
        bytes: &[u8],
        from: usize,
        cancel: &CancelToken,
    ) -> Option<Vec<Range<usize>>> {
        let mut places = Vec::new();
        let mut at = from;
        while at <= bytes.len()
            && let Some(found) = self.bytes.as_ref().and_then(|it| it.find_at(bytes, at))
        {
            if cancel.is_cancelled() {
                return None;
            }
            // Past an empty match (`a*`), which is none, the next one may begin.
            at = found.end().max(found.start() + 1);
            places.extend((!found.is_empty()).then_some(found.range()));
        }
        Some(places)
    }

    /// Whether a line of `text` matches.
    fn is_in(&self, text: &str) -> bool {
        match self.regex.find(text) {
            None => false,
            // A match over a line break (`a\s+b`) is none; another one may lie in one line.
            Some(found) if found.as_str().contains('\n') => {
                text.lines().any(|line| self.regex.is_match(line))
            }
            Some(_) => true,
        }
    }

    /// Where the lines of `text` match, in bytes, from the first on. An empty match (`a*`) is none.
    pub fn places_in(&self, text: &str) -> Vec<Range<usize>> {
        self.places(text, || true).unwrap_or_default()
    }

    /// Where the lines of `text` match, as [`Self::places_in`] tells them; `None` once `cancel` has
    /// stopped it: a pattern may take long with a long line.
    pub fn places_unless(&self, text: &str, cancel: &CancelToken) -> Option<Vec<Range<usize>>> {
        self.places(text, || !cancel.is_cancelled())
    }

    fn places(&self, text: &str, goes_on: impl Fn() -> bool) -> Option<Vec<Range<usize>>> {
        let is_end = |c: char| matches!(c, '\n' | '\r');
        let mut places: Vec<Range<usize>> = Vec::new();
        let mut over = None;
        for found in self.regex.find_iter(text) {
            if !goes_on() {
                return None;
            }
            if found.as_str().contains(is_end) {
                over = Some(found.start());
                break;
            }
            places.extend((!found.is_empty()).then_some(found.range()));
        }
        let Some(over) = over else {
            return Some(places);
        };
        // A match over a line end is none, and the pattern makes more of them. From the line it
        // begins in on, each line is looked at by itself: to look for the next match in all that
        // follows, each time, would take the square of its length.
        let mut from = text[..over].rfind(is_end).map_or(0, |at| at + 1);
        places.retain(|place| place.start < from);
        for line in text[from..].split(is_end) {
            for found in self.regex.find_iter(line) {
                if !goes_on() {
                    return None;
                }
                let place = from + found.start()..from + found.end();
                places.extend((!found.is_empty()).then_some(place));
            }
            from += line.len() + 1;
        }
        Some(places)
    }

    /// Reads `file` until a line matches or it ends. `cancel` is looked at between blocks, and
    /// ends the reading with an error of kind [`io::ErrorKind::Interrupted`].
    pub fn found_in(&self, file: &mut dyn Read, cancel: &CancelToken) -> io::Result<Found> {
        let mut block = vec![0; BLOCK];
        let mut filled = 0;
        let mut decoder = None;
        let mut at_start = true;
        // The text not matched yet: the last line so far, and what was decoded after it.
        let mut text = String::new();
        loop {
            if cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            // A block is filled before it is looked at: a stream may give a few bytes at a time.
            while filled < block.len() {
                match file.read(&mut block[filled..]) {
                    Ok(0) => break,
                    Ok(read) => filled += read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            let last = filled < block.len();
            // The first bytes that are not ASCII tell the encoding, and no few of them do, at the
            // end of a block: they wait for those that follow.
            let ascii = block[..filled].iter().take_while(|byte| byte.is_ascii());
            let ascii = ascii.count();
            let waits = decoder.is_none() && !last && filled - ascii < WAITING && ascii > 0;
            let taken = if waits { ascii } else { filled };
            let bytes = &block[..taken];
            if decoder.is_none() && (!bytes.is_ascii() || bytes.contains(&0)) {
                // A mark is one only where the file starts.
                let told = if at_start {
                    text_encoding(bytes, last)
                } else {
                    unmarked_encoding(bytes, last).map(|encoding| (encoding, 0))
                };
                let Some((encoding, mark)) = told else {
                    return Ok(Found::NotText);
                };
                let mut started = encoding.new_decoder_without_bom_handling();
                decode(&mut started, &bytes[mark..], &mut text, last);
                decoder = Some(started);
            } else if let Some(decoder) = decoder.as_mut() {
                decode(decoder, bytes, &mut text, last);
            } else {
                // ASCII so far, which every encoding this tells reads as it is.
                let mut plain = UTF_8.new_decoder_without_bom_handling();
                decode(&mut plain, bytes, &mut text, true);
            }
            block.copy_within(taken..filled, 0);
            filled -= taken;
            at_start = false;
            if last {
                return Ok(if self.is_in(&text) {
                    Found::Yes
                } else {
                    Found::No
                });
            }
            if let Some(end) = text.rfind('\n') {
                if self.is_in(&text[..end]) {
                    return Ok(Found::Yes);
                }
                text.drain(..=end);
            }
            if text.len() > MAX_LINE {
                if self.is_in(&text) {
                    return Ok(Found::Yes);
                }
                let mut keep = text.len() - OVERLAP;
                while !text.is_char_boundary(keep) {
                    keep += 1;
                }
                text.drain(..keep);
            }
        }
    }
}

/// Decodes `bytes` onto the end of `text`; what is no text in the encoding becomes `U+FFFD`.
fn decode(decoder: &mut encoding_rs::Decoder, bytes: &[u8], text: &mut String, last: bool) {
    let room = decoder
        .max_utf8_buffer_length(bytes.len())
        .unwrap_or(bytes.len().saturating_mul(3));
    text.reserve(room);
    let _ = decoder.decode_to_string(bytes, text, last);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str, regex: bool, ignore_case: bool) -> ContentPattern {
        ContentPattern::new(text, regex, ignore_case)
            .expect("a pattern")
            .expect("something to find")
    }

    fn look(pattern: &ContentPattern, bytes: &[u8]) -> Found {
        pattern
            .found_in(&mut &*bytes, &CancelToken::new())
            .expect("readable")
    }

    #[test]
    fn all_places_of_a_text_are_told_line_by_line() {
        let places = |text: &str, regex: bool, within: &str| {
            let places = pattern(text, regex, true).places_in(within);
            let places = places.into_iter().map(|place| within[place].to_owned());
            places.collect::<Vec<_>>()
        };
        assert_eq!(places("ab", false, "ab AB\r\nxab"), ["ab", "AB", "ab"]);
        assert_eq!(places("가나", false, "다가나가나"), ["가나", "가나"]);
        // Empty matches are none, and what follows them is found.
        assert_eq!(places("b*", true, "가bb나b"), ["bb", "b"]);
        // What goes over a line end is none, but its first line may match by itself, and so may
        // the lines after it.
        assert_eq!(places(r"a\s*b?", true, "xa \nb a\r\nab"), ["a ", "a", "ab"]);
        assert_eq!(places(r"\s+b", true, "a\nb\n b"), [" b"]);
        // A line begins with `^` only at its beginning, after such a match too.
        assert_eq!(places(r"^x|a\s+b|c", true, "xca\nb\nxx"), ["x", "c", "x"]);
        assert_eq!(places("a", false, ""), [""; 0]);
        // One over a line end is followed by one that begins in the middle of a line.
        assert_eq!(
            places("[^,]+", true, "a,b\nc,d\r\n\r\ne"),
            ["a", "b", "c", "d", "e"]
        );
        assert_eq!(
            places("x[^,]*|b", true, "bxa\nb,xb\nb"),
            ["b", "xa", "b", "xb", "b"]
        );
    }

    /// A match that goes on over the ends of lines is looked for once, not from each line to the
    /// end of the text.
    #[test]
    fn a_pattern_that_goes_over_line_ends_takes_no_longer() {
        let line = "2026-12-23 12:00:00 INFO a line of a log with no comma in it\n";
        let text = line.repeat(1024 * 1024 / line.len());
        let every = pattern("[^,]+", true, true);
        let begun = std::time::Instant::now();
        assert_eq!(every.places_in(&text).len(), text.lines().count());
        // It takes some hundredths of a second; line after line it took a minute.
        assert!(begun.elapsed() < std::time::Duration::from_secs(10));
        let stop = CancelToken::new();
        assert!(every.places_unless(&text, &stop).is_some());
        stop.cancel();
        assert_eq!(every.places_unless(&text, &stop), None);
    }

    #[test]
    fn bytes_are_found_by_their_letters_and_by_their_digits() {
        let of = |text: &str, regex: bool| ContentPattern::of_bytes(text, regex, true);
        let places = |text: &str, regex: bool, bytes: &[u8], from: usize| {
            let pattern = of(text, regex)
                .expect("a pattern")
                .expect("something to find");
            let places = pattern.places_in_bytes(bytes, from, &CancelToken::new());
            let places = places.expect("nothing stops it").into_iter();
            places.map(|at| (at.start, at.end)).collect::<Vec<_>>()
        };
        let jpeg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\xff\xd8";
        assert_eq!(places("ff d8", false, jpeg, 0), [(0, 2), (11, 13)]);
        assert_eq!(places("FFD8", false, jpeg, 1), [(11, 13)]);
        assert_eq!(places("jfif", false, jpeg, 0), [(6, 10)]);
        // Digits may be meant as letters too, and no digits are never bytes.
        assert_eq!(places("10", false, b"\x10 10", 0), [(0, 1), (2, 4)]);
        assert_eq!(places("d8f", false, b"\xd8\x0f D8F", 0), [(3, 6)]);
        // The case of a byte is not ignored: 0x41 is no 0x61.
        assert_eq!(places("41", false, b"aA", 0), [(1, 2)]);
        assert_eq!(places("가", false, "나가".as_bytes(), 0), [(3, 6)]);
        // In an expression each byte is one.
        assert_eq!(places(r"\xff.", true, jpeg, 0), [(0, 2), (2, 4), (11, 13)]);
        assert_eq!(places(r"^\xff", true, jpeg, 2), []);
        assert_eq!(places("x*", true, b"axxb", 0), [(1, 3)]);
        let korean = "\u{0}가나다\u{0}".as_bytes();
        assert_eq!(places("[가-나]+", true, korean, 0), [(1, 7)]);
        assert_eq!(places("가.", true, korean, 0), [(1, 7)]);
        assert_eq!(of("(", true), Err(PatternError::Invalid));
        assert_eq!(of("", false), Ok(None));
        assert_ne!(of("ff", false), ContentPattern::new("ff", false, true));
        let stop = CancelToken::new();
        stop.cancel();
        let pattern = of("ff", false).expect("a pattern").expect("something");
        assert_eq!(pattern.places_in_bytes(jpeg, 0, &stop), None);
    }

    #[test]
    fn a_text_is_found_as_it_is_ignoring_case_by_choice() {
        let any = pattern("Total (1)", false, true);
        assert_eq!(look(&any, b"a\nthe TOTAL (1) is\n"), Found::Yes);
        assert_eq!(look(&any, b"total 1"), Found::No);
        assert_eq!(look(&any, b""), Found::No);
        let exact = pattern("Total", false, false);
        assert_eq!(look(&exact, b"total"), Found::No);
        assert_eq!(look(&exact, b"Total"), Found::Yes);
    }

    #[test]
    fn korean_is_found_in_every_encoding_it_is_written_in() {
        let text = "첫 줄입니다.\r\n오늘 회의에서는 설계안의 두 번째 판을 검토했습니다.\r\n끝\r\n";
        let (euc_kr, _, _) = encoding_rs::EUC_KR.encode(text);
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let mut utf16_be = vec![0xFE, 0xFF];
        utf16_be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let mut marked = vec![0xEF, 0xBB, 0xBF];
        marked.extend(text.as_bytes());
        for (name, bytes) in [
            ("UTF-8", text.as_bytes()),
            ("UTF-8 with a mark", &marked),
            ("EUC-KR", &euc_kr),
            ("UTF-16LE", &utf16),
            ("UTF-16BE", &utf16_be),
        ] {
            assert_eq!(
                look(&pattern("설계안", false, true), bytes),
                Found::Yes,
                "{name}"
            );
            assert_eq!(
                look(&pattern("설계도", false, true), bytes),
                Found::No,
                "{name}"
            );
            // The mark is no part of the first line, and `\r` none of any.
            assert_eq!(
                look(&pattern("^첫", true, true), bytes),
                Found::Yes,
                "{name}"
            );
            assert_eq!(
                look(&pattern("^끝$", true, true), bytes),
                Found::Yes,
                "{name}"
            );
        }
    }

    #[test]
    fn an_encoding_shows_where_the_ascii_ends() {
        // More than a block of ASCII, then Korean in EUC-KR.
        let (korean, _, _) = encoding_rs::EUC_KR.encode("회의록입니다. 설계안을 검토했습니다.");
        let mut bytes = b"0123456789abcde\n".repeat(BLOCK / 16 + 100);
        bytes.extend_from_slice(&korean);
        assert_eq!(look(&pattern("설계안", false, true), &bytes), Found::Yes);
    }

    /// The first byte that is not ASCII is the last of a block: what it begins is in the next one.
    #[test]
    fn a_letter_over_the_edge_of_a_block_tells_the_encoding() {
        let (korean, _, _) = encoding_rs::EUC_KR.encode("회의록입니다. 설계안을 검토했습니다.");
        for before in 0..4 {
            let mut bytes = b"0123456789abcde\n".repeat(BLOCK / 16);
            bytes.truncate(BLOCK - before);
            bytes.extend_from_slice(&korean);
            assert_eq!(look(&pattern("회의록", false, true), &bytes), Found::Yes);
            // More than a block after it.
            bytes.extend(b"a".repeat(2 * BLOCK));
            bytes.extend_from_slice(b" needle");
            assert_eq!(look(&pattern("needle", false, true), &bytes), Found::Yes);
        }
    }

    #[test]
    fn a_mark_inside_a_file_is_none() {
        // The bytes of UTF-16's mark, at the start of the second block of a file in no Unicode.
        let mut bytes = b"0123456789abcde\n".repeat(BLOCK / 16);
        bytes.extend_from_slice(b"\xFF\xFE is not a mark here, needle\n");
        assert_eq!(look(&pattern("needle", false, true), &bytes), Found::Yes);
    }

    #[test]
    fn text_over_the_edge_of_a_block_is_found() {
        // The text, and a syllable of it, lie over the first edge.
        for shift in 0..12 {
            let mut bytes = b"a".repeat(BLOCK - 6 - shift);
            bytes[10] = b'\n';
            bytes.extend_from_slice("가나다라마바사".as_bytes());
            bytes.extend_from_slice(&b"b".repeat(BLOCK));
            let wanted = pattern("나다라마", false, true);
            assert_eq!(look(&wanted, &bytes), Found::Yes, "{shift}");
        }
    }

    #[test]
    fn a_line_longer_than_what_is_held_is_matched_in_parts() {
        let mut bytes = b"x".repeat(3 * MAX_LINE);
        let at = 2 * MAX_LINE + 17;
        bytes[at..at + 6].copy_from_slice(b"needle");
        assert_eq!(look(&pattern("needle", false, true), &bytes), Found::Yes);
        assert_eq!(look(&pattern("needles", false, true), &bytes), Found::No);
        // Over the edge of a part.
        let mut bytes = "가".repeat(MAX_LINE).into_bytes();
        bytes.extend_from_slice("나다".as_bytes());
        assert_eq!(look(&pattern("가가나다", false, true), &bytes), Found::Yes);
    }

    #[test]
    fn a_match_stays_in_one_line() {
        let across = pattern(r"foo\s+bar", true, true);
        assert_eq!(look(&across, b"foo\nbar\n"), Found::No);
        // One across a break does not hide one in a line after it.
        assert_eq!(look(&across, b"foo\nbar\nfoo  bar\n"), Found::Yes);
        let ends = pattern("^b.*r$", true, true);
        assert_eq!(look(&ends, b"foo\r\nbazaar\r\nx"), Found::Yes);
        assert_eq!(look(&ends, b"foo bar\r\nx"), Found::No);
        assert_eq!(look(&pattern("a.b", true, true), b"a\r\nb a\nb"), Found::No);
    }

    #[test]
    fn a_file_that_is_no_text_is_given_up() {
        let any = pattern("a", false, true);
        assert_eq!(look(&any, b"PK\x03\x04\x00\x00a"), Found::NotText);
        assert_eq!(look(&any, b"\x00"), Found::NotText);
    }

    #[test]
    fn a_text_that_is_no_pattern_says_why() {
        assert_eq!(ContentPattern::new("", true, true), Ok(None));
        assert_eq!(
            ContentPattern::new("(", true, true),
            Err(PatternError::Invalid)
        );
        assert!(ContentPattern::new("(", false, true).is_ok());
        assert_eq!(
            ContentPattern::new(&"a".repeat(MAX_PATTERN_CHARS + 1), false, true),
            Err(PatternError::TooLong)
        );
        assert_eq!(
            ContentPattern::new(r"\w{200}\w{200}\w{200}", true, true),
            Err(PatternError::TooComplex)
        );
    }

    #[test]
    fn a_reading_stops_when_it_is_told_to() {
        /// Ends no text: it gives bytes until the token it holds is cancelled.
        struct Endless(CancelToken, usize);
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.1 += 1;
                if self.1 == 3 {
                    self.0.cancel();
                }
                buffer.fill(b'x');
                Ok(buffer.len())
            }
        }
        let cancel = CancelToken::new();
        let mut file = Endless(cancel.clone(), 0);
        let error = pattern("needle", false, true)
            .found_in(&mut file, &cancel)
            .expect_err("stopped");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(file.1, 3);
    }
}
