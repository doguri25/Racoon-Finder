//! Reading text files by their rows.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use encoding_rs::{
    BIG5, EUC_JP, EUC_KR, Encoding, GB18030, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};
use rf_preview::shown::{Language, Tone, hex};
use rf_preview::text::{Hit, Row, Spot, TextError, TextFile, Way};
use rf_search::ContentPattern;
use rf_vfs::{CancelToken, ReadStream};

const PIECE: usize = 4096;

fn open(bytes: &[u8]) -> TextFile {
    open_in(bytes, None)
}

fn open_in(bytes: &[u8], encoding: Option<&'static Encoding>) -> TextFile {
    open_as(bytes, encoding.map_or(Way::Told, Way::In))
}

fn open_as(bytes: &[u8], way: Way) -> TextFile {
    TextFile::open(Box::new(Cursor::new(bytes.to_vec())), way).expect("it reads")
}

fn counted(mut file: TextFile) -> TextFile {
    let go = CancelToken::new();
    while !file.count_on(&go).expect("it counts") {}
    file
}

fn all(file: &mut TextFile) -> Vec<Row> {
    file.rows(Spot::Byte(0), usize::MAX).expect("rows")
}

fn texts(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|row| row.text.as_str()).collect()
}

fn pattern(text: &str, regex: bool, ignore_case: bool) -> ContentPattern {
    ContentPattern::new(text, regex, ignore_case)
        .expect("a pattern")
        .expect("not empty")
}

fn utf16(text: &str, big: bool) -> Vec<u8> {
    let units = text.encode_utf16();
    units
        .flat_map(|unit| {
            if big {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            }
        })
        .collect()
}

/// Numbers that look random and are the same each time.
struct Dice(u64);

impl Dice {
    fn throw(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(sides).expect("few")).expect("fewer")
    }
}

#[test]
fn rows_are_the_lines_of_the_file() {
    for (bytes, lines) in [
        (
            "one\ntwo\r\nthree\rfour",
            vec!["one", "two", "three", "four"],
        ),
        ("one\n", vec!["one"]),
        ("one\n\n", vec!["one", ""]),
        ("\r\n\r\n", vec!["", ""]),
        ("\n\r", vec!["", ""]),
        ("a", vec!["a"]),
        ("", vec![]),
    ] {
        let mut file = open(bytes.as_bytes());
        let rows = all(&mut file);
        assert_eq!(texts(&rows), lines, "{bytes:?}");
        assert!(rows.iter().all(|row| row.first));
        let mut file = counted(file);
        assert_eq!(file.lines(), u64::try_from(lines.len()).expect("few"));
        for (number, row) in (1..).zip(all(&mut file)) {
            assert_eq!(row.line, Some(number));
            assert_eq!(file.line_start(number).expect("read"), Some(row.start));
        }
        assert_eq!(file.line_start(0).expect("read"), None);
        assert_eq!(file.line_start(file.lines() + 1).expect("read"), None);
    }
}

#[test]
fn a_byte_order_mark_is_no_text() {
    let mut file = counted(open("\u{feff}첫 줄\n둘".as_bytes()));
    assert_eq!((file.encoding(), file.start()), (UTF_8, 3));
    assert_eq!(texts(&all(&mut file)), ["첫 줄", "둘"]);
    for big in [false, true] {
        let mut file = open(&utf16("\u{feff}첫\r\n둘\n", big));
        assert_eq!(file.encoding(), if big { UTF_16BE } else { UTF_16LE });
        assert_eq!(texts(&all(&mut file)), ["첫", "둘"]);
    }
}

#[test]
fn a_line_end_across_two_reads_is_one() {
    // Around where one read of 64 KB ends, and one of 1 MB.
    for (size, slack) in [(64 * 1024, 3), (1024 * 1024, 3)] {
        for before in size - slack..=size + slack {
            let mut bytes = b"0123456\n".repeat(before / 8);
            bytes.resize(before, b'x');
            bytes.extend(b"\r\nlast");
            let mut file = counted(open(&bytes));
            // The full lines, and the one the line end ends, which may be empty.
            let lines = before / 8 + 1;
            assert_eq!(file.lines(), u64::try_from(lines + 1).expect("few"));
            let rows = all(&mut file);
            assert_eq!(rows.len(), lines + 1, "{before}");
            assert_eq!(rows[lines].text, "last");
        }
    }
}

#[test]
fn a_file_of_one_line_comes_in_pieces() {
    let bytes = vec![b'x'; 3 * 1024 * 1024 + 5];
    let mut file = counted(open(&bytes));
    let rows = all(&mut file);
    assert_eq!(rows.len(), bytes.len().div_ceil(PIECE));
    assert_eq!(file.lines(), 1);
    assert!(rows[0].first && !rows[1].first);
    assert!(rows.iter().all(|row| row.line == Some(1)));
    // One that is as long as a piece is one, and one byte more makes two.
    for (length, pieces) in [(PIECE, 1), (PIECE + 1, 2), (2 * PIECE, 2)] {
        let mut bytes = vec![b'x'; length];
        bytes.extend(b"\r\ny");
        let rows = all(&mut open(&bytes));
        assert_eq!(rows.len(), pieces + 1, "{length}");
        assert_eq!(rows[pieces].text, "y");
    }
}

#[test]
fn no_character_is_cut() {
    let text = "가나다 abc 漢字 ｱｲ ".repeat(3_000);
    let plain = "가나다 abc 漢字 ".repeat(3_000);
    let far = "\u{1F600}가\u{20000}a".repeat(3_000);
    let encoded = |encoding: &'static Encoding, text: &str| {
        let (bytes, _, lost) = encoding.encode(text);
        assert!(!lost);
        bytes.into_owned()
    };
    for (encoding, text, bytes) in [
        (UTF_8, &far, far.as_bytes().to_vec()),
        (UTF_16LE, &far, utf16(&far, false)),
        (UTF_16BE, &far, utf16(&far, true)),
        (EUC_KR, &plain, encoded(EUC_KR, &plain)),
        (GB18030, &far, encoded(GB18030, &far)),
        (
            SHIFT_JIS,
            &text.replace("가나다", "かな"),
            encoded(SHIFT_JIS, &text.replace("가나다", "かな")),
        ),
    ] {
        // Moved on by a character at a time, so that every kind of cut comes.
        for before in 0..5 {
            let ahead = "x".repeat(before);
            let mut moved = match encoding {
                _ if encoding == UTF_16LE => utf16(&ahead, false),
                _ if encoding == UTF_16BE => utf16(&ahead, true),
                _ => ahead.clone().into_bytes(),
            };
            moved.extend(&bytes);
            let mut file = open_in(&moved, Some(encoding));
            let rows = all(&mut file);
            assert!(rows.len() > 5);
            let whole = format!("{ahead}{text}");
            assert!(
                texts(&rows).concat() == whole,
                "{} {before}",
                encoding.name()
            );
            // From anywhere in it, not counted: whole characters from there on.
            if [UTF_8, UTF_16LE, UTF_16BE].contains(&encoding) {
                for at in file.end() / 2..file.end() / 2 + 8 {
                    let rows = file.rows(Spot::Byte(at), 2).expect("rows");
                    assert!(
                        !rows[0].text.contains('\u{fffd}'),
                        "{} {at}",
                        encoding.name()
                    );
                }
            }
        }
    }
}

#[test]
fn utf16_letters_with_a_line_feed_in_them_end_no_line() {
    // The bytes of these have 0x0A and 0x0D in them, and so do two of them side by side.
    let text = "ਅഅഊ\u{0a00}\u{000a}ऊ\u{0d0a}中\u{0d00}\r\nz";
    for big in [false, true] {
        let mut file = open_in(
            &utf16(text, big),
            Some(if big { UTF_16BE } else { UTF_16LE }),
        );
        let rows = all(&mut file);
        assert_eq!(texts(&rows), ["ਅഅഊ\u{0a00}", "ऊ\u{0d0a}中\u{0d00}", "z"]);
    }
}

#[test]
fn the_first_letters_past_ascii_tell_the_encoding() {
    let mut bytes = b"log line of nothing but ascii\n".repeat(5_000);
    let start = bytes.len();
    let korean = "오늘 회의에서는 설계안의 두 번째 판을 검토했습니다.";
    let (line, _, _) = EUC_KR.encode(korean);
    bytes.extend(line.iter());
    let mut file = open(&bytes);
    assert_eq!(file.encoding(), UTF_8);
    assert_eq!(all(&mut open(&bytes)).last().expect("a row").text, korean);
    let end = file.end();
    let last = file.rows_before(end, 1).expect("rows");
    assert_eq!(texts(&last), [korean]);
    assert_eq!(last[0].start, u64::try_from(start).expect("near"));
    assert_eq!(file.encoding(), EUC_KR);
    assert_eq!(counted(open(&bytes)).encoding(), EUC_KR);
}

/// A log that begins in ASCII is often looked at from its end, or from anywhere in it: what is read
/// first may begin in the middle of a character.
#[test]
fn an_encoding_is_not_told_by_a_part_of_a_character() {
    let line = "2026-12-23 오늘 회의에서는 설계안의 두 번째 판을 검토했습니다\n";
    let without_ends = "오늘 회의에서는 설계안의 두 번째 판을 검토했습니다 ";
    for encoding in [UTF_8, EUC_KR] {
        for (text, times) in [(line, 3_000), (without_ends, 60_000)] {
            let (text, _, _) = encoding.encode(text);
            for tail in 0..12 {
                let mut bytes = b"service started, nothing but ascii here\n".repeat(2_000);
                bytes.extend(text.repeat(times));
                bytes.extend(b"x".repeat(tail));
                let end = u64::try_from(bytes.len()).expect("near");
                for at in [end, end / 2, end / 2 + 1] {
                    let mut file = open(&bytes);
                    let rows = if at == end {
                        file.rows_before(at, 30)
                    } else {
                        file.rows(Spot::Byte(at), 30)
                    };
                    let rows = rows.expect("rows");
                    let place = format!("{} {times} {tail} {at}", encoding.name());
                    assert_eq!(file.encoding(), encoding, "{place}");
                    assert!(!texts(&rows).concat().contains('\u{fffd}'), "{place}");
                }
            }
        }
    }
}

#[test]
fn the_first_letter_past_ascii_may_be_cut_by_the_end_of_a_read() {
    let (line, _, _) = EUC_KR.encode("한국어 문서입니다. 오늘은 설계안을 검토했습니다.\n");
    for size in [64 * 1024, 1024 * 1024] {
        let mut bytes = b"ascii only\n".repeat(size / 11 + 1);
        bytes.truncate(size - 1);
        bytes.extend(line.repeat(500));
        assert_eq!(counted(open(&bytes)).encoding(), EUC_KR, "{size}");
    }
}

#[test]
fn nothing_but_the_letters_tells_the_encoding() {
    // A block of NULs that a crash left in a log.
    let (line, _, _) = EUC_KR.encode("한국어 문서입니다. 오늘은 설계안을 검토했습니다.\n");
    let mut bytes = b"ascii only\n".repeat(20_000);
    bytes.extend(line.repeat(20));
    bytes.extend([0; 512]);
    bytes.extend(line.repeat(20));
    assert_eq!(counted(open(&bytes)).encoding(), EUC_KR);
}

/// Characters of four bytes at the end of what is read at once.
#[test]
fn no_character_is_cut_at_the_end_of_a_read() {
    let far = GB18030.encode("\u{1F600}").0.into_owned();
    let rare = vec![0x8F, 0xB0, 0xA1];
    for (encoding, letter, encoded) in [(GB18030, '\u{1F600}', far), (EUC_JP, '\u{4e02}', rare)] {
        for short in 1..encoded.len() {
            let mut bytes = b"a".repeat(PIECE - 2);
            bytes.push(b'\n');
            // The character begins `short` before the end of the read.
            bytes.extend(b"b".repeat(15 * PIECE));
            bytes.resize(16 * PIECE - short, b'c');
            bytes.extend(&encoded);
            bytes.extend(b"d".repeat(100_000));
            let mut file = open_in(&bytes, Some(encoding));
            let rows = all(&mut file);
            let text = texts(&rows).concat();
            assert!(text.contains(letter), "{} {short}", encoding.name());
            assert!(!text.contains('\u{fffd}'), "{} {short}", encoding.name());
            let mut file = counted(open_in(&bytes, Some(encoding)));
            assert!(all(&mut file) == counted_rows(rows), "{}", encoding.name());
        }
    }
}

/// `rows`, numbered as a counted file numbers them.
fn counted_rows(mut rows: Vec<Row>) -> Vec<Row> {
    let mut line = 0;
    for row in &mut rows {
        line += u64::from(row.first);
        row.line = Some(line);
    }
    rows
}

#[test]
fn what_is_no_text_is_told_and_can_be_read_all_the_same() {
    let bytes = b"PK\x03\x04\x00\x00binary".to_vec();
    assert!(open(&bytes).is_bytes());
    let controls: Vec<u8> = (1..=8).cycle().take(200).collect();
    assert!(open(&controls).is_bytes());
    assert!(!open(b"text\n").is_bytes() && open_as(b"text\n", Way::Bytes).is_bytes());
    assert_eq!(all(&mut open_in(&bytes, Some(WINDOWS_1252))).len(), 1);
    // Bytes that are no characters show as such.
    let broken = [b"ab\xFF\xFEcd\n".as_slice(), "가".as_bytes()].concat();
    let mut file = open_in(&broken, Some(UTF_8));
    assert_eq!(texts(&all(&mut file)), ["ab\u{fffd}\u{fffd}cd", "가"]);
}

/// What the rows of `bytes` are, found by going through all of them: where each begins and
/// whether a line begins with it.
fn plainly(bytes: &[u8]) -> Vec<(usize, bool)> {
    let mut rows = Vec::new();
    let (mut start, mut first) = (0, true);
    while start < bytes.len() {
        rows.push((start, first));
        let rest = &bytes[start..];
        let end = rest.iter().position(|byte| matches!(byte, b'\n' | b'\r'));
        let end = end.unwrap_or(rest.len());
        first = end <= PIECE;
        start += if first {
            let two = rest[end..].starts_with(b"\r\n");
            (end + 1 + usize::from(two)).min(rest.len())
        } else {
            PIECE
        };
    }
    rows
}

#[test]
fn any_row_is_found_from_any_place() {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
    let near = |at: usize| u64::try_from(at).expect("near");
    for round in 0..200 {
        let mut bytes = Vec::new();
        for _ in 0..dice.throw(400) {
            let long = dice.throw(40) == 0;
            let length = dice.throw(if long { 20_000 } else { 90 });
            bytes.extend(std::iter::repeat_n(
                b'a' + u8::try_from(round % 26).expect("a letter"),
                length,
            ));
            bytes.extend([&b"\n"[..], b"\r\n", b"\r", b"\n\n"][dice.throw(4)]);
        }
        let rows = plainly(&bytes);
        let counts = round % 2 == 0;
        let mut file = open(&bytes);
        if counts {
            file = counted(file);
        }
        let mut numbers = Vec::new();
        for (_, first) in &rows {
            numbers.push(numbers.last().copied().unwrap_or(0) + u64::from(*first));
        }
        for _ in 0..20 {
            if rows.is_empty() {
                break;
            }
            let at = dice.throw(bytes.len());
            let index = rows.partition_point(|(start, _)| *start <= at) - 1;
            let count = 1 + dice.throw(30);
            let wanted = &rows[index..(index + count).min(rows.len())];
            for spot in [Spot::Byte(near(at)), Spot::Row(near(rows[index].0))] {
                let read = file.rows(spot, count).expect("rows");
                let starts: Vec<_> = read.iter().map(|row| (row.start, row.first)).collect();
                let same: Vec<_> = wanted
                    .iter()
                    .map(|(at, first)| (near(*at), *first))
                    .collect();
                assert_eq!(starts, same, "{round} {spot:?}");
                if counts {
                    let lines: Vec<_> = read.iter().filter_map(|row| row.line).collect();
                    assert_eq!(lines, numbers[index..index + wanted.len()], "{round}");
                }
            }
            let before = file.rows_before(near(rows[index].0), count).expect("rows");
            let starts: Vec<_> = before.iter().map(|row| row.start).collect();
            let same: Vec<_> = rows[index.saturating_sub(count)..index]
                .iter()
                .map(|(at, _)| near(*at))
                .collect();
            assert_eq!(starts, same, "{round} before {index}");
        }
    }
}

/// Texts with bytes changed, cut out and put in, read in every encoding from every side: nothing
/// panics, the rows are one after another, and going through them comes to the end.
#[test]
fn damaged_texts_do_no_harm() {
    let korean = "오늘 회의\t검토\r\n漢字 abc\n".repeat(400) + &"가a漢".repeat(3_000);
    let mut dice = Dice(0x2545_F491_4F6C_DD1D);
    let encodings = [
        UTF_8,
        UTF_16LE,
        UTF_16BE,
        EUC_KR,
        SHIFT_JIS,
        GB18030,
        BIG5,
        EUC_JP,
        WINDOWS_1252,
    ];
    let samples = [
        korean.as_bytes().to_vec(),
        utf16(&korean, false),
        EUC_KR.encode(&korean).0.into_owned(),
        GB18030.encode(&korean).0.into_owned(),
    ];
    let wanted = pattern("abc|검토", true, true);
    let go = CancelToken::new();
    for round in 0..32 {
        let mut bytes = samples[round % samples.len()].clone();
        for _ in 0..=dice.throw(40) {
            let at = dice.throw(bytes.len());
            let byte = u8::try_from(dice.throw(256)).expect("a byte");
            match dice.throw(4) {
                0 => bytes.insert(at, byte),
                1 => drop(bytes.drain(at..(at + dice.throw(50)).min(bytes.len()))),
                _ => bytes[at] = byte,
            }
        }
        for encoding in encodings {
            let mut file = open_in(&bytes, Some(encoding));
            let end = file.end();
            let at = u64::try_from(dice.throw(bytes.len())).expect("near");
            for rows in [
                file.rows(Spot::Byte(at), 40).expect("rows"),
                file.rows(Spot::Row(at), 40).expect("rows"),
                file.rows_before(at, 40).expect("rows"),
                file.rows_before(end, 40).expect("rows"),
            ] {
                assert!(rows.windows(2).all(|two| two[0].next == two[1].start));
                assert!(
                    rows.iter()
                        .all(|row| row.start < row.next && row.next <= end)
                );
            }
            let mut file = counted(file);
            let rows = all(&mut file);
            assert_eq!(rows.last().map(|row| row.next), Some(end));
            assert_eq!(rows.last().and_then(|row| row.line), Some(file.lines()));
            file.hits_on(&wanted, at, u64::MAX, &go).expect("searched");
            file.hits_back(&wanted, at, &go).expect("searched");
        }
    }
}

#[test]
fn the_end_of_a_long_line_shows_before_it_is_counted() {
    let text = "가나다라마바사 ".repeat(200_000);
    let mut file = open(text.as_bytes());
    let end = file.end();
    let rows = file.rows_before(end, 10).expect("rows");
    assert_eq!(rows.len(), 10);
    assert!(rows.windows(2).all(|two| two[0].next == two[1].start));
    assert_eq!(rows[9].next, end);
    let shown = texts(&rows).concat();
    assert!(text.ends_with(&shown) && !shown.contains('\u{fffd}'));
    assert!(rows.iter().all(|row| row.line.is_none() && !row.first));
    // Going on from one of them goes on with the next.
    let more = file.rows(Spot::Row(rows[4].start), 3).expect("rows");
    assert_eq!(more[0].start, rows[4].start);
    // Counted, the rows are those of the index, and the number is there.
    let mut file = counted(file);
    let rows = file.rows(Spot::Byte(rows[4].start), 1).expect("rows");
    assert_eq!(rows[0].line, Some(1));
    let before = file.rows_before(rows[0].start, 1).expect("rows");
    assert_eq!(before[0].next, rows[0].start);
}

#[test]
fn the_text_between_two_rows_is_that_of_the_file() {
    let mut file = open("a\tb\r\n가\n끝".as_bytes());
    let rows = all(&mut file);
    let go = CancelToken::new();
    let text = file.text(rows[0].start, rows[1].next, &go);
    assert_eq!(text.as_deref(), Ok("a\tb\r\n가\n"));
    go.cancel();
    assert_eq!(file.text(0, 5, &go), Err(TextError::Cancelled));
}

/// Every place that matches, going through the file from its start and from its end.
fn both_ways(file: &mut TextFile, pattern: &ContentPattern) -> [Vec<Hit>; 2] {
    let go = CancelToken::new();
    let mut on = Vec::new();
    let mut from = file.start();
    while from < file.end() {
        let (hits, next) = file
            .hits_on(pattern, from, u64::MAX, &go)
            .expect("searched");
        assert!(next > from);
        on.extend(hits);
        from = next;
    }
    let mut back = Vec::new();
    let mut until = file.end();
    while until > file.start() {
        let (hits, from) = file.hits_back(pattern, until, &go).expect("searched");
        assert!(from < until);
        back.extend(hits.into_iter().rev());
        until = from;
    }
    back.reverse();
    [on, back]
}

/// The same, which is the same both ways.
fn hits(file: &mut TextFile, pattern: &ContentPattern) -> Vec<Hit> {
    let [on, back] = both_ways(file, pattern);
    assert!(back == on, "{} and {}", back.len(), on.len());
    on
}

#[test]
fn places_that_match_are_found_both_ways() {
    let text = "Alpha beta\r\nalphaalpha\n가나 ALPHA 다\n";
    for bytes in [text.as_bytes().to_vec(), EUC_KR.encode(text).0.into_owned()] {
        let encoding = if bytes.len() == text.len() {
            UTF_8
        } else {
            EUC_KR
        };
        let mut file = open_in(&bytes, Some(encoding));
        let rows = all(&mut file);
        let any = hits(&mut file, &pattern("alpha", false, true));
        let places: Vec<_> = any.iter().map(|hit| (hit.row, hit.at, hit.len)).collect();
        let [first, second, third] = [rows[0].start, rows[1].start, rows[2].start];
        // The place in the row is one of its text, whatever the encoding of the file.
        let wanted = [(first, 0, 5), (second, 0, 5), (second, 5, 5), (third, 7, 5)];
        assert_eq!(places, wanted);
        let own = hits(&mut file, &pattern("alpha", false, false));
        assert_eq!(own, any[1..3]);
        assert_eq!(hits(&mut file, &pattern("gamma", false, true)), []);
        // Nothing matches over the end of a line, and `^` is where one begins.
        assert_eq!(hits(&mut file, &pattern(r"beta\s+alpha", true, true)), []);
        assert_eq!(hits(&mut file, &pattern("^alpha", true, true)), any[..2]);
        assert_eq!(hits(&mut file, &pattern("a*", true, false)).len(), 5);
    }
}

#[test]
fn places_across_rows_and_reads_are_found() {
    // One line of 3 MB with a word at each of these places, some over the end of a piece, some
    // over the end of a read.
    let mut bytes = vec![b'.'; 3 * 1024 * 1024];
    let megabyte = 1024 * 1024;
    let places = [
        0,
        PIECE - 2,
        10 * PIECE,
        megabyte - 3,
        megabyte + PIECE - 1,
        2 * megabyte,
    ];
    for at in places {
        bytes[at..at + 6].copy_from_slice(b"needle");
    }
    for counts in [false, true] {
        let mut file = open(&bytes);
        if counts {
            file = counted(file);
        }
        let found: Vec<_> = hits(&mut file, &pattern("needle", false, false))
            .iter()
            .map(|hit| usize::try_from(hit.row).expect("near") + hit.at)
            .collect();
        assert_eq!(found, places);
        let first = hits(&mut file, &pattern("^.", true, false));
        assert_eq!(first.len(), 1);
    }
    // The same in many lines.
    let mut lines = b"nothing to see in this line\n".repeat(100_000);
    lines[1_500_000..1_500_006].copy_from_slice(b"needle");
    assert_eq!(
        hits(&mut open(&lines), &pattern("needle", false, false)).len(),
        1
    );
}

/// In a line that is not counted, the rows are cut wherever they were looked at first.
#[test]
fn each_place_of_a_long_line_is_found_once() {
    for encoding in [UTF_8, EUC_KR] {
        for unit in [
            "가나다라마바사아자차needle",
            "abcdefghijklmnopqrstuvwneedle",
        ] {
            let (part, _, _) = encoding.encode(unit);
            let times = 3 * 1024 * 1024 / part.len();
            let bytes = part.repeat(times);
            let wanted = pattern("needle", false, false);
            let found = both_ways(&mut open_in(&bytes, Some(encoding)), &wanted);
            let found = found.map(|hits| hits.len());
            assert_eq!(found, [times, times], "{} {unit}", encoding.name());
            // Round from a row in its middle, back to there.
            let mut file = open_in(&bytes, Some(encoding));
            let top = file.rows(Spot::Byte(2_500_123), 1).expect("rows")[0].start;
            let go = CancelToken::new();
            let mut count = 0;
            for (mut from, end) in [(top, file.end()), (0, top)] {
                while from < end {
                    let (hits, next) = file.hits_on(&wanted, from, end, &go).expect("searched");
                    count += hits.len();
                    assert!(from < next && next <= end);
                    from = next;
                }
                assert_eq!(from, end);
            }
            assert_eq!(count, times, "{} {unit} from {top}", encoding.name());
        }
    }
}

/// A file that counts the bytes that are read of it.
#[derive(Debug)]
struct Metered(Cursor<Vec<u8>>, Arc<AtomicU64>);

impl Read for Metered {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let read = self.0.read(into)?;
        self.1
            .fetch_add(u64::try_from(read).expect("near"), Ordering::Relaxed);
        Ok(read)
    }
}

impl Seek for Metered {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl ReadStream for Metered {}

#[test]
fn a_file_is_read_once_to_be_counted_and_once_to_be_searched() {
    let bytes = b"a line of a log that is not very long at all\n".repeat(200_000);
    let all = u64::try_from(bytes.len()).expect("near");
    let read = Arc::new(AtomicU64::new(0));
    let stream = Box::new(Metered(Cursor::new(bytes), Arc::clone(&read)));
    let mut file = counted(TextFile::open(stream, Way::Told).expect("it reads"));
    let some_more = all + all / 5;
    assert!(read.swap(0, Ordering::Relaxed) < some_more);
    // From the start and from the end.
    assert_eq!(hits(&mut file, &pattern("needle", false, true)), []);
    assert!(read.swap(0, Ordering::Relaxed) < 2 * some_more);
}

#[test]
fn a_search_that_is_stopped_stops() {
    let mut file = open(b"needle\n");
    let stop = CancelToken::new();
    stop.cancel();
    let wanted = pattern("needle", false, false);
    let stopped = Err(TextError::Cancelled);
    assert_eq!(file.hits_on(&wanted, 0, u64::MAX, &stop), stopped);
    assert_eq!(file.hits_back(&wanted, 7, &stop), stopped);
    assert_eq!(file.count_on(&stop), Err(TextError::Cancelled));
    // Each part is a small one.
    let mut file = open(&b"needle\n".repeat(1_000_000));
    let (hits, next) = file
        .hits_on(&wanted, 0, u64::MAX, &CancelToken::new())
        .expect("searched");
    assert!((100_000..200_000).contains(&hits.len()) && next < 1_100_000);
}

/// A file that another program writes to, or that goes, while it is open.
#[derive(Clone, Debug)]
struct Moving {
    bytes: Arc<Mutex<Option<Vec<u8>>>>,
    at: u64,
}

impl Moving {
    fn with<T>(&self, work: impl FnOnce(&Vec<u8>) -> T) -> io::Result<T> {
        let bytes = self.bytes.lock().expect("no panic");
        bytes
            .as_ref()
            .map(work)
            .ok_or_else(|| io::ErrorKind::NotConnected.into())
    }
}

impl Read for Moving {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let at = self.at;
        let read = self.with(|bytes| {
            let mut from = Cursor::new(bytes);
            from.set_position(at);
            from.read(into)
        })??;
        self.at += u64::try_from(read).expect("near");
        Ok(read)
    }
}

impl Seek for Moving {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = self.at;
        self.at = self.with(|bytes| {
            let mut from = Cursor::new(bytes);
            from.set_position(at);
            from.seek(to)
        })??;
        Ok(self.at)
    }
}

impl ReadStream for Moving {
    fn size_and_time(&self) -> rf_core::Result<Option<(u64, Option<std::time::SystemTime>)>> {
        let length = self.with(Vec::len).unwrap_or(0);
        Ok(Some((u64::try_from(length).expect("near"), None)))
    }
}

#[test]
fn a_file_that_changes_or_goes_is_told() {
    let moving = Moving {
        bytes: Arc::new(Mutex::new(Some(b"line\n".repeat(50_000)))),
        at: 0,
    };
    let mut file = TextFile::open(Box::new(moving.clone()), Way::Told).expect("it reads");
    assert!(!file.is_stale());
    // It grew: what was there reads on.
    let set = |bytes: Option<Vec<u8>>| *moving.bytes.lock().expect("no panic") = bytes;
    set(Some(b"line\n".repeat(60_000)));
    assert_eq!(file.rows(Spot::Byte(0), 2).map(|rows| rows.len()), Ok(2));
    assert!(file.is_stale());
    assert_eq!(file.end(), 250_000);
    // It is shorter: its end is not there.
    set(Some(b"line\n".repeat(10)));
    assert_eq!(file.rows_before(250_000, 2), Err(TextError::Changed));
    set(None);
    assert_eq!(file.rows(Spot::Byte(0), 2), Err(TextError::Gone));
}

/// A file of the same length without the lines that were counted: a line is not looked for in all
/// of the rest of it.
#[test]
fn a_line_that_is_gone_is_told() {
    let moving = Moving {
        bytes: Arc::new(Mutex::new(Some(b"line\n".repeat(50_000)))),
        at: 0,
    };
    let opened = TextFile::open(Box::new(moving.clone()), Way::Told);
    let mut file = counted(opened.expect("it reads"));
    assert_eq!(file.line_start(20_000), Ok(Some(99_995)));
    *moving.bytes.lock().expect("no panic") = Some(b"x".repeat(250_000));
    assert_eq!(file.line_start(20_000), Err(TextError::Changed));
}

/// A file that says it has another length than it has.
#[derive(Debug)]
struct Wrong(Cursor<Vec<u8>>, u64);

impl Read for Wrong {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.0.read(into)
    }
}

impl Seek for Wrong {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

impl ReadStream for Wrong {
    fn size_and_time(&self) -> rf_core::Result<Option<(u64, Option<std::time::SystemTime>)>> {
        Ok(Some((self.1, None)))
    }
}

/// The files the system makes up as they are read say that they are empty (`/proc`), or have a page
/// (`/sys`).
#[test]
fn a_file_that_does_not_tell_its_length_is_read() {
    for (lines, said) in [(1, 0), (1, 4096), (1_000, 0)] {
        let bytes = b"always [madvise] never\n".repeat(lines);
        let opened = TextFile::open(Box::new(Wrong(Cursor::new(bytes), said)), Way::Told);
        let mut file = counted(opened.expect("it reads"));
        assert_eq!(
            texts(&all(&mut file)),
            vec!["always [madvise] never"; lines]
        );
        assert!(!file.is_stale());
    }
}

fn wide(length: usize) -> u64 {
    u64::try_from(length).expect("near")
}

fn short(place: u64) -> usize {
    usize::try_from(place).expect("near")
}

/// A file of so many bytes, each of them the last digits of the number of its block of 1 KB, with
/// something at one place.
#[derive(Debug)]
struct Made {
    length: u64,
    at: u64,
    needle: (u64, &'static [u8]),
}

impl Read for Made {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        for byte in into {
            if self.at == self.length {
                break;
            }
            let own = self.at.checked_sub(self.needle.0);
            let own = own.and_then(|at| self.needle.1.get(usize::try_from(at).ok()?));
            let block = (self.at / 1024).to_le_bytes()[0];
            *byte = own.copied().unwrap_or(block);
            (self.at, done) = (self.at + 1, done + 1);
        }
        Ok(done)
    }
}

impl Seek for Made {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => at,
            SeekFrom::End(_) => self.length,
            SeekFrom::Current(_) => self.at,
        };
        Ok(self.at)
    }
}

impl ReadStream for Made {}

#[test]
fn bytes_show_sixteen_in_a_row() {
    let bytes: Vec<u8> = (0..40).collect();
    let mut file = open_as(&bytes, Way::Bytes);
    assert!(file.is_counted());
    assert_eq!((file.start(), file.end(), file.lines()), (0, 40, 3));
    let rows = all(&mut file);
    assert_eq!(
        texts(&rows),
        [
            "00 01 02 03 04 05 06 07  08 09 0a 0b 0c 0d 0e 0f  ................",
            "10 11 12 13 14 15 16 17  18 19 1a 1b 1c 1d 1e 1f  ................",
            "20 21 22 23 24 25 26 27                            !\"#$%&'",
        ]
    );
    for (index, row) in rows.iter().enumerate() {
        let index = wide(index);
        assert_eq!((row.start, row.line), (16 * index, Some(index + 1)));
        assert_eq!(
            hex::bytes(&row.text).collect::<Vec<_>>(),
            bytes[short(row.start)..short(row.next)]
        );
        assert_eq!(row.tones.last().map(|(end, _)| *end), Some(row.text.len()));
    }
    // Any byte leads to its row, and any number of rows to theirs.
    assert_eq!(file.rows(Spot::Byte(20), 1), Ok(vec![rows[1].clone()]));
    assert_eq!(file.rows(Spot::Row(21), 9), Ok(rows[1..].to_vec()));
    assert_eq!(file.rows(Spot::Byte(999), 9), Ok(rows[2..].to_vec()));
    assert_eq!(file.rows_before(32, 1), Ok(vec![rows[1].clone()]));
    assert_eq!(file.rows_before(40, 9), Ok(rows.clone()));
    assert_eq!(file.line_start(3), Ok(Some(32)));
    assert_eq!(
        (file.line_start(0), file.line_start(4)),
        (Ok(None), Ok(None))
    );
    let go = CancelToken::new();
    let copied = file.text(16, 40, &go).expect("it reads");
    assert_eq!(copied.lines().collect::<Vec<_>>(), texts(&rows[1..]));
    let mut empty = open_as(b"", Way::Bytes);
    assert_eq!((all(&mut empty), empty.lines()), (Vec::new(), 0));
}

#[test]
fn the_digits_of_a_byte_have_a_place() {
    let row = hex::cells(&[0xAB; 16]);
    let text: String = row.iter().map(|span| span.text.as_str()).collect();
    for place in 0..16 {
        let column = hex::column(place);
        assert_eq!(&text[column..column + 2], "ab");
        assert_eq!(hex::place(column), place);
        assert_eq!(hex::place(column + 1), place);
        assert_eq!(hex::place(column + 2), place + 1);
    }
    assert_eq!((text.len(), hex::LETTERS), (66, 50));
    assert_eq!(hex::place(60), 16);
}

/// Nothing is counted: the end of a file of 5 GB is there at once.
#[test]
fn the_end_of_a_large_file_is_there_at_once() {
    let length = 5 * 1024 * 1024 * 1024 + 7;
    let needle = (length - 1_000_000, &b"\xff\xd8needle\xff"[..]);
    let stream = Box::new(Made {
        length,
        at: 0,
        needle,
    });
    let mut file = TextFile::open(stream, Way::Bytes).expect("it reads");
    let last = file.rows_before(length, 2).expect("rows");
    assert_eq!(last[1].start, length - 7);
    assert_eq!(last[1].line, Some(length.div_ceil(16)));
    let wanted = ContentPattern::of_bytes("ff d8", false, true);
    let wanted = wanted.expect("a pattern").expect("not empty");
    let (found, _) = file
        .hits_back(&wanted, length, &CancelToken::new())
        .expect("it reads");
    let place = needle.0 % 16;
    let expected = Hit {
        row: needle.0 - place,
        at: hex::column(short(place)),
        len: 2,
    };
    assert_eq!(found, [expected]);
}

#[test]
fn bytes_are_found_over_the_ends_of_rows_and_of_what_is_read() {
    const PART: usize = 1024 * 1024;
    let mut bytes = vec![0_u8; 2 * PART + 100];
    // Over the end of a row, over the end of a part that is read at a time, and at the very end.
    let places = [0, 14, PART - 2, PART, PART + 30, bytes.len() - 4];
    for place in places {
        bytes[place..place + 4].copy_from_slice(b"\x01xyz");
    }
    // The one at the end of the first part is written over by the next.
    let places = [0, 14, PART, PART + 30, bytes.len() - 4];
    let mut file = open_as(&bytes, Way::Bytes);
    let pattern = ContentPattern::of_bytes("01 78 79", false, true);
    let pattern = pattern.expect("a pattern").expect("not empty");
    let expected: Vec<Hit> = places
        .iter()
        .map(|place| Hit {
            row: wide(place - place % 16),
            at: hex::column(place % 16),
            len: 3,
        })
        .collect();
    assert_eq!(hits(&mut file, &pattern), expected);
}

fn tones(row: &Row) -> Vec<(&str, Tone)> {
    let mut from = 0;
    let tone = |(end, tone): &(usize, Tone)| {
        let part = &row.text[from..*end];
        from = *end;
        (part, *tone)
    };
    row.tones.iter().map(tone).collect()
}

fn rust() -> &'static Language {
    Language::of("a.rs", "").expect("known")
}

/// The rows from `from` on with their tones.
fn told(file: &mut TextFile, from: u64, count: usize) -> Vec<Row> {
    let mut rows = file.rows(Spot::Byte(from), count).expect("rows");
    file.tell(&mut rows).expect("it reads");
    rows
}

#[test]
fn the_words_of_a_language_are_told() {
    let long = format!("let long = \"{}\";", "x".repeat(5_000));
    let text = format!("let a = 1; // one\n/* on\nlet b = 2;\n*/ let c;\n{long}\nlet d;");
    let mut file = open(text.as_bytes());
    let mut rows = all(&mut file);
    file.tell(&mut rows).expect("it reads");
    assert!(rows.iter().all(|row| row.tones.is_empty()));
    file.speaks(rust());
    file.tell(&mut rows).expect("it reads");
    assert_eq!(
        tones(&rows[0]),
        [
            ("let", Tone::Keyword),
            (" a = ", Tone::Plain),
            ("1", Tone::Number),
            ("; ", Tone::Plain),
            ("// one", Tone::Comment),
        ]
    );
    assert_eq!(tones(&rows[2]), [("let b = 2;", Tone::Comment)]);
    assert_eq!(
        tones(&rows[3])[..2],
        [("*/", Tone::Comment), (" ", Tone::Plain)]
    );
    // The letters go on in the next row of their line, whichever row is the first.
    let whole = (rows[4].text.len(), Tone::Letters);
    assert_eq!(rows[4].tones[2..], [whole]);
    let end = rows[5].text.len();
    let end = [(end - 1, Tone::Letters), (end, Tone::Plain)];
    assert_eq!(rows[5].tones, end);
    let from = rows[5].start;
    assert_eq!(told(&mut file, from, 2), rows[5..7]);
    assert_eq!(told(&mut file, from, 1), rows[5..6]);
    assert_eq!(tones(&rows[6])[0], ("let", Tone::Keyword));
    let mut none = Vec::new();
    assert_eq!(file.tell(&mut none), Ok(()));
    // In another encoding the same words mean the same.
    let mut wide = vec![0xFF, 0xFE];
    wide.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let mut file = open(&wide);
    file.speaks(rust());
    let first = |rows: &[Row]| {
        rows[..4]
            .iter()
            .map(|row| row.tones.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(first(&told(&mut file, 0, 4)), first(&rows));
}

/// A line of a megabyte has no colors, in none of its rows; what is around it has.
#[test]
fn the_words_of_a_very_long_line_are_not_told() {
    let long = "x = 1; ".repeat(150_000);
    let text = format!("let a;\n{long}\nlet b;\n");
    let mut file = open(text.as_bytes());
    file.speaks(rust());
    let rows = told(&mut file, 0, 1_000);
    assert!(rows.len() > 250, "{}", rows.len());
    for row in &rows {
        assert_eq!(
            row.tones.len(),
            if row.text.starts_with("let") { 2 } else { 0 }
        );
    }
    // From its middle, and from its last rows.
    for at in [100, rows.len() - 3] {
        assert_eq!(told(&mut file, rows[at].start, 2), rows[at..at + 2]);
    }
}

/// What a comment or letters over lines leave open is known wherever the rows begin, as far as the
/// file was read from its start or the comment began near.
#[test]
fn a_comment_that_began_above_is_known() {
    let line = "let line = \"of a program\"; // and more\n";
    let open_at = 30_000;
    let mut text = line.repeat(open_at);
    text.push_str("/*\n");
    text.push_str(&line.repeat(300));
    text.push_str("*/\n");
    text.push_str(&line.repeat(30_000));
    let mut file = open(text.as_bytes());
    file.speaks(rust());
    let begins = wide(line.len() * open_at);
    assert!(begins > 1024 * 1024, "further than is read at once");
    let is_comment = |rows: &[Row]| {
        let comment = |row: &Row| tones(row).iter().all(|(_, tone)| *tone == Tone::Comment);
        rows.iter().all(comment)
    };
    // Far from where anything is known, and more than some lines below its beginning, it is not
    // seen; near that it is.
    let inside = begins + 3 + wide(line.len() * 280);
    assert!(!is_comment(&told(&mut file, inside, 5)));
    let near_it = begins + 3 + wide(line.len() * 100);
    assert!(is_comment(&told(&mut file, near_it, 5)));
    // Whoever goes there from the start sees it all along.
    let mut from = 0;
    while from < inside {
        told(&mut file, from, 5);
        from += 500_000;
    }
    assert!(is_comment(&told(&mut file, inside, 5)));
    let after = begins + wide(line.len() * 310);
    assert!(!is_comment(&told(&mut file, after, 5)));
    assert!(!is_comment(&told(&mut file, 0, 5)));
}

#[test]
fn bytes_that_match_over_the_edge_of_a_part_are_told_once() {
    // The search goes through the file in parts of a power of two.
    let mut file = open_as(&vec![0; 3 << 20], Way::Bytes);
    let pattern = ContentPattern::of_bytes("00 00 00", false, true);
    let pattern = pattern.expect("a pattern").expect("something to find");
    let (mut from, mut hits) = (0, Vec::new());
    while from < file.end() {
        let (some, next) = file
            .hits_on(&pattern, from, u64::MAX, &CancelToken::new())
            .expect("it reads");
        hits.extend(some.iter().map(|hit| hit.row + hex::place(hit.at) as u64));
        assert!(next > from);
        from = next;
    }
    assert_eq!(hits.len(), (3 << 20) / 3);
    assert!(hits.windows(2).all(|pair| pair[0] + 3 == pair[1]));
}

#[test]
fn a_file_that_ends_within_a_letter_keeps_its_encoding() {
    let text = "기록 1\n기록 2\n기";
    let cut = &text.as_bytes()[..text.len() - 1];
    let file = TextFile::open(Box::new(Cursor::new(cut.to_vec())), Way::Told);
    assert_eq!(file.expect("it opens").encoding(), UTF_8);
}
