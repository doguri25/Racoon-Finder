//! Reading text files by their rows.

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex};

use encoding_rs::{
    BIG5, EUC_JP, EUC_KR, Encoding, GB18030, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252,
};
use rf_preview::text::{Hit, Row, Spot, TextError, TextFile};
use rf_search::ContentPattern;
use rf_vfs::{CancelToken, ReadStream};

const PIECE: usize = 4096;

fn open(bytes: &[u8]) -> TextFile {
    open_in(bytes, None)
}

fn open_in(bytes: &[u8], encoding: Option<&'static Encoding>) -> TextFile {
    let stream = Box::new(Cursor::new(bytes.to_vec()));
    TextFile::open(stream, encoding)
        .expect("it reads")
        .expect("it is text")
}

fn counted(mut file: TextFile) -> TextFile {
    while !file.count_on().expect("it counts") {}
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

#[test]
fn what_is_no_text_is_told_and_can_be_read_all_the_same() {
    let bytes = b"PK\x03\x04\x00\x00binary".to_vec();
    let opened = TextFile::open(Box::new(Cursor::new(bytes.clone())), None);
    assert!(opened.expect("it reads").is_none());
    let controls: Vec<u8> = (1..=8).cycle().take(200).collect();
    let opened = TextFile::open(Box::new(Cursor::new(controls)), None);
    assert!(opened.expect("it reads").is_none());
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
            file.hit_after(&wanted, at, None, &go).expect("searched");
            file.hit_before(&wanted, at, 9, &go).expect("searched");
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

/// Every place that matches, from the first on and from the last back.
fn hits(file: &mut TextFile, pattern: &ContentPattern) -> Vec<Hit> {
    let go = CancelToken::new();
    let mut all = Vec::new();
    file.each_hit(pattern, &go, |hits| {
        all.extend(hits);
        ControlFlow::Continue(())
    })
    .expect("it is searched");
    let mut on = Vec::new();
    let mut from = (file.start(), None);
    while let Some(hit) = file
        .hit_after(pattern, from.0, from.1, &go)
        .expect("searched")
    {
        from = (hit.row, Some(hit.at));
        on.push(hit);
    }
    assert_eq!(on, all);
    let last = file.rows_before(file.end(), 1).expect("rows");
    let mut from = last.first().map_or((0, 0), |row| (row.start, usize::MAX));
    let mut back = Vec::new();
    while let Some(hit) = file
        .hit_before(pattern, from.0, from.1, &go)
        .expect("searched")
    {
        from = (hit.row, hit.at);
        back.push(hit);
    }
    back.reverse();
    assert_eq!(back, all);
    all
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

#[test]
fn a_search_that_is_stopped_stops() {
    let mut file = open(b"needle\n");
    let stop = CancelToken::new();
    stop.cancel();
    let wanted = pattern("needle", false, false);
    let found = file.hit_after(&wanted, 0, None, &stop);
    assert_eq!(found, Err(TextError::Cancelled));
    // It has enough after the first part.
    let mut file = open(&b"needle\n".repeat(1_000_000));
    let mut parts = 0;
    let go = CancelToken::new();
    file.each_hit(&wanted, &go, |_| {
        parts += 1;
        ControlFlow::Break(())
    })
    .expect("searched");
    assert_eq!(parts, 1);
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
    let opened = TextFile::open(Box::new(moving.clone()), None);
    let mut file = opened.expect("it reads").expect("text");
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
