//! What an FTP server tells of its files: the lines of LIST, which are for people to read and look as each
//! server likes, and those of MLSD and MLST, which are for programs.
//!
//! Names are bytes here, as they stand there: how they are written is found out from all of them together.
//! A line that makes no sense is no item, and never stands for one that it might be.

use std::time::{Duration, UNIX_EPOCH};

use rf_core::{Entry, EntryKind};

const DAY: i64 = 86_400;

/// What a day is that has no hour: in nearly every zone noon of a day is that same day.
const NOON: i64 = DAY / 2;

/// How many words of a line are looked at. The names of a user and a group have blanks in them at times.
const WORDS: usize = 24;

/// The zones are so far apart, and no farther from the one in Greenwich.
const QUARTER: i64 = 900;
const FARTHEST: i64 = 15 * 3600;

/// A line of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    Item(Item),
    /// The folder that is listed, or the one above it.
    Itself,
    /// The sum at the top, or nothing at all.
    Nothing,
    Unread,
}

/// An item of a list, as far as the server tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Item {
    pub(crate) name: Vec<u8>,
    pub(crate) kind: EntryKind,
    /// Of a file.
    pub(crate) size: u64,
    pub(crate) when: When,
    /// Where a link leads to, where that is told.
    pub(crate) target: Option<Vec<u8>>,
}

/// When something was written, in seconds from the beginning of 1970 on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Unknown,
    Exact(i64),
    /// To the minute, by the clock on the wall where the server is.
    Minute(i64),
    /// Only the day is known.
    Day(i64),
}

impl Item {
    pub(crate) fn new(name: &[u8], kind: EntryKind) -> Item {
        Item {
            name: name.to_vec(),
            kind,
            size: 0,
            when: When::Unknown,
            target: None,
        }
    }

    /// As everybody else knows an item. `offset` is how many seconds the clock of the server is ahead of
    /// the one in Greenwich; without it a time by that clock is none.
    pub(crate) fn entry(&self, offset: Option<i64>) -> Entry {
        let mut entry = Entry::new("", self.kind);
        entry.size = self.size;
        let seconds = match self.when {
            When::Unknown => None,
            When::Exact(seconds) | When::Day(seconds) => Some(seconds),
            When::Minute(seconds) => offset.map(|offset| seconds - offset),
        };
        entry.modified = seconds.and_then(|seconds| {
            let time = Duration::from_secs(seconds.unsigned_abs());
            if seconds < 0 {
                UNIX_EPOCH.checked_sub(time)
            } else {
                UNIX_EPOCH.checked_add(time)
            }
        });
        entry
    }
}

/// How far the clock of a server is ahead that lists a file as written at `listed`, and when it is asked
/// for just that says `told`. None when the file was written in between.
pub(crate) fn offset_of(listed: i64, told: i64) -> Option<i64> {
    let ahead = listed - told;
    let offset = (ahead + QUARTER / 2).div_euclid(QUARTER) * QUARTER;
    ((ahead - offset).abs() <= 60 && offset.abs() <= FARTHEST).then_some(offset)
}

/// Reads a line of MLSD, or the one of MLST: `type=file;size=1;modify=20270101120000; name`.
pub(crate) fn read_facts(line: &[u8]) -> Line {
    let end = line.windows(2).position(|two| two == b"; ");
    let Some(end) = end.or_else(|| line.iter().position(|byte| *byte == b' ')) else {
        return Line::Unread;
    };
    let (facts, name) = (&line[..end], &line[end..]);
    let name = name.strip_prefix(b";").unwrap_or(name);
    let Some(name @ [_, ..]) = name.strip_prefix(b" ") else {
        return Line::Unread;
    };
    let (mut item, mut kind, mut size) = (Item::new(name, EntryKind::Other), None, None);
    let mut is_any = false;
    for fact in facts.split(|byte| *byte == b';') {
        let Some(equals) = fact.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        is_any = true;
        let (fact, value) = (&fact[..equals], &fact[equals + 1..]);
        if fact.eq_ignore_ascii_case(b"type") {
            if value.eq_ignore_ascii_case(b"cdir") || value.eq_ignore_ascii_case(b"pdir") {
                return Line::Itself;
            }
            kind = Some(kind_told(value));
            item.target = target_told(value);
        } else if fact.eq_ignore_ascii_case(b"size") {
            size = number(value);
        } else if fact.eq_ignore_ascii_case(b"modify") {
            item.when = seconds_of(value).map_or(When::Unknown, When::Exact);
        }
    }
    if !is_any {
        return Line::Unread;
    }
    // Only a file has a size.
    let guessed = size.map_or(EntryKind::Other, |_| EntryKind::File);
    item.kind = kind.unwrap_or(guessed);
    if item.kind == EntryKind::File {
        item.size = size.unwrap_or(0);
    }
    Line::Item(item)
}

fn kind_told(value: &[u8]) -> EntryKind {
    let value = value.to_ascii_lowercase();
    match value.as_slice() {
        b"file" => EntryKind::File,
        b"dir" => EntryKind::Dir,
        link if link.starts_with(b"os.unix=slink") || link.starts_with(b"os.unix=symlink") => {
            EntryKind::Symlink
        }
        _ => EntryKind::Other,
    }
}

/// The target in `OS.unix=slink:/where/to`.
fn target_told(value: &[u8]) -> Option<Vec<u8>> {
    let (kind, target) = value.split_at_checked(b"os.unix=slink:".len())?;
    let is_told = kind.eq_ignore_ascii_case(b"os.unix=slink:") && !target.is_empty();
    is_told.then(|| target.to_vec())
}

/// Reads a line of LIST. It may not say of which year a time is: then it is from the last twelve months
/// before `now`.
pub(crate) fn read_list(line: &[u8], now: i64) -> Line {
    let words = Words::of(line);
    let Some(first) = words.get(0) else {
        return Line::Nothing;
    };
    // In the language of the server: what is not of ASCII is not read, and no item has just two words.
    let is_foreign = words.at.len() == 2 && first.iter().all(|byte| !byte.is_ascii());
    let is_sum = |word: &[u8]| word.iter().all(u8::is_ascii_digit);
    if (is_foreign || first.eq_ignore_ascii_case(b"total")) && words.get(1).is_some_and(is_sum) {
        return Line::Nothing;
    }
    let item = if first[0].is_ascii_digit() {
        read_windows(&words)
    } else {
        read_unix(&words, now)
    };
    match item {
        Some(item) if item.name == b"." || item.name == b".." => Line::Itself,
        Some(item) if !item.name.is_empty() => Line::Item(item),
        _ => Line::Unread,
    }
}

/// The first words of a line, and where they are in it.
struct Words<'a> {
    line: &'a [u8],
    at: Vec<(usize, usize)>,
}

impl<'a> Words<'a> {
    fn of(line: &'a [u8]) -> Words<'a> {
        let (mut at, mut begun) = (Vec::new(), None);
        for (index, byte) in line.iter().enumerate() {
            match (byte == &b' ' || byte == &b'\t', begun) {
                (false, None) => begun = Some(index),
                (true, Some(from)) => {
                    at.push((from, index));
                    begun = None;
                    if at.len() == WORDS {
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(from) = begun {
            at.push((from, line.len()));
        }
        Words { line, at }
    }

    fn get(&self, index: usize) -> Option<&'a [u8]> {
        let (from, to) = *self.at.get(index)?;
        Some(&self.line[from..to])
    }

    /// What comes after the word `index` and the blank behind it.
    fn after(&self, index: usize) -> Option<&'a [u8]> {
        let (_, end) = *self.at.get(index)?;
        self.line.get(end + 1..)
    }
}

/// `-rw-r--r-- 1 user group 1234 Dec 24 09:30 name`, in all its kinds. What is before the size differs the
/// most, so the line is read from its time on, which is after a number.
fn read_unix(words: &Words<'_>, now: i64) -> Option<Item> {
    let kind = kind_of(words.get(0)?)?;
    let (size, when, last) = (2..words.at.len()).find_map(|at| {
        let size = number(words.get(at - 1)?)?;
        let (when, long) = time_at(words, at, now)?;
        Some((size, when, at + long - 1))
    })?;
    let mut item = Item::new(words.after(last)?, kind);
    item.when = when;
    match kind {
        EntryKind::File => item.size = size,
        EntryKind::Symlink => {
            if let Some((name, target)) = split_link(&item.name, size) {
                (item.name, item.target) = (name.to_vec(), Some(target.to_vec()));
            }
        }
        _ => {}
    }
    Some(item)
}

fn kind_of(rights: &[u8]) -> Option<EntryKind> {
    let (kind, rights) = rights.split_first()?;
    // After the nine there can be a sign that there is more than rights to it.
    let is_right = |byte: &u8| b"rwxsStTlL-".contains(byte);
    if !rights.get(..9)?.iter().all(is_right) {
        return None;
    }
    Some(match kind {
        b'-' => EntryKind::File,
        b'd' => EntryKind::Dir,
        b'l' => EntryKind::Symlink,
        _ => EntryKind::Other,
    })
}

/// The name and the target of a link that is written `name -> target`. Both can have such an arrow in
/// them: the length of a link is that of its target.
fn split_link(text: &[u8], length: u64) -> Option<(&[u8], &[u8])> {
    const ARROW: &[u8] = b" -> ";
    let arrows = || {
        let all = text.windows(ARROW.len()).enumerate();
        all.filter(|(_, four)| *four == ARROW).map(|(at, _)| at)
    };
    let fits = |at: &usize| (text.len() - at - ARROW.len()) as u64 == length;
    let at = arrows().find(fits).or_else(|| arrows().next())?;
    let (name, target) = (&text[..at], &text[at + ARROW.len()..]);
    (!name.is_empty() && !target.is_empty()).then_some((name, target))
}

/// The time that begins with the word `at`, and how many words it is long.
fn time_at(words: &Words<'_>, at: usize, now: i64) -> Option<(When, usize)> {
    let (one, two) = (words.get(at)?, words.get(at + 1)?);
    if let Some((year, month, day)) = numbers_of(one) {
        let (hour, minute) = clock(two)?;
        let has_zone = words.get(at + 2).is_some_and(is_zone);
        let when = minute_of(year, month, day, hour, minute);
        return Some((when, if has_zone { 3 } else { 2 }));
    }
    let month_first = month_of(one).zip(day_of(two));
    let (month, day) = month_first.or_else(|| month_of(two).zip(day_of(one)))?;
    let three = words.get(at + 2)?;
    if let Some(year) = year_of(three) {
        let when = seconds(year, month, day, NOON).map_or(When::Unknown, When::Day);
        return Some((when, 3));
    }
    let (hour, minute) = clock(three)?;
    // With seconds there is a year as well.
    let has_seconds = three.split(|byte| *byte == b':').count() == 3;
    let year = words.get(at + 3).filter(|_| has_seconds).and_then(year_of);
    if let Some(year) = year {
        return Some((minute_of(year, month, day, hour, minute), 4));
    }
    // The clock of the server may be ahead of the one here.
    let latest = now + DAY;
    let (this_year, _, _) = date_of(latest);
    let found = [this_year, this_year - 1].into_iter().find_map(|year| {
        let when = seconds(year, month, day, (hour * 60 + minute) * 60)?;
        (when <= latest).then_some(when)
    });
    Some((found.map_or(When::Unknown, When::Minute), 3))
}

/// `12-24-26  09:30PM  1234 name`, and `<DIR>` in the place of the size.
fn read_windows(words: &Words<'_>) -> Option<Item> {
    let (date, time, size) = (words.get(0)?, words.get(1)?, words.get(2)?);
    let (year, month, day) = numbers_of(date)?;
    let (hour, minute) = clock(time)?;
    let name = words.after(2)?;
    let mut item = if size.starts_with(b"<") {
        let kind = match size.to_ascii_uppercase().as_slice() {
            b"<DIR>" => EntryKind::Dir,
            b"<JUNCTION>" | b"<SYMLINK>" | b"<SYMLINKD>" => EntryKind::Symlink,
            _ => return None,
        };
        // The names of files and folders stand below one another.
        let blanks = name.iter().take(9).take_while(|byte| **byte == b' ');
        Item::new(&name[blanks.count()..], kind)
    } else {
        let digits: Vec<u8> = size.iter().copied().filter(|byte| *byte != b',').collect();
        let mut item = Item::new(name, EntryKind::File);
        item.size = number(&digits)?;
        item
    };
    item.when = minute_of(year, month, day, hour, minute);
    Some(item)
}

fn number(digits: &[u8]) -> Option<u64> {
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// A number of at most so many digits.
fn small(digits: &[u8], most: usize) -> Option<i64> {
    let number = number(digits).filter(|_| digits.len() <= most)?;
    i64::try_from(number).ok()
}

/// Year, month and day of `2026-12-24`, `12-24-2026` or `12-24-26`.
fn numbers_of(word: &[u8]) -> Option<(i64, i64, i64)> {
    let separator = *word.iter().find(|byte| !byte.is_ascii_digit())?;
    if separator != b'-' && separator != b'/' {
        return None;
    }
    let mut parts = word.split(|byte| *byte == separator);
    let (one, two, three) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    if one.len() == 4 {
        return Some((small(one, 4)?, small(two, 2)?, small(three, 2)?));
    }
    let year = small(three, 4)?;
    let year = match three.len() {
        4 => year,
        2 if year < 70 => 2000 + year,
        2 => 1900 + year,
        _ => return None,
    };
    Some((year, small(one, 2)?, small(two, 2)?))
}

/// Hour and minute of `9:30`, `09:30:15.123`, `09:30PM` or `09:30p`.
fn clock(word: &[u8]) -> Option<(i64, i64)> {
    let digits = word.iter().rposition(u8::is_ascii_digit)? + 1;
    let (time, half) = word.split_at(digits);
    let mut parts = time.split(|byte| *byte == b':');
    let (hour, minute) = (small(parts.next()?, 2)?, parts.next()?);
    if minute.len() != 2 || parts.count() > 1 {
        return None;
    }
    let minute = small(minute, 2)?;
    let hour = match half.to_ascii_lowercase().as_slice() {
        b"" => hour,
        b"a" | b"am" if (1..=12).contains(&hour) => hour % 12,
        b"p" | b"pm" if (1..=12).contains(&hour) => hour % 12 + 12,
        _ => return None,
    };
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// `+0900`
fn is_zone(word: &[u8]) -> bool {
    matches!(word, [b'+' | b'-', digits @ ..] if digits.len() == 4 && number(digits).is_some())
}

fn year_of(word: &[u8]) -> Option<i64> {
    small(word, 4).filter(|year| (1900..3000).contains(year))
}

/// The digits that `word` begins with, when nothing of ASCII comes after them: where the months are
/// counted, a word for it stands behind the number.
fn counted(word: &[u8]) -> (Option<i64>, bool) {
    let end = word.iter().position(|byte| !byte.is_ascii_digit());
    let (digits, rest) = word.split_at(end.unwrap_or(word.len()));
    let is_foreign = rest.iter().all(|byte| !byte.is_ascii());
    (
        small(digits, 2).filter(|_| is_foreign),
        is_foreign && !rest.is_empty(),
    )
}

fn month_of(word: &[u8]) -> Option<i64> {
    const MONTHS: &[u8] = b"janfebmaraprmayjunjulaugsepoctnovdec";
    if let (Some(month @ 1..=12), true) = counted(word) {
        return Some(month);
    }
    let word = word.to_ascii_lowercase();
    let mut months = (1..).zip(MONTHS.chunks(3));
    months.find(|(_, month)| *month == word).map(|(at, _)| at)
}

fn day_of(word: &[u8]) -> Option<i64> {
    counted(word).0.filter(|day| (1..=31).contains(day))
}

fn minute_of(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> When {
    let second = (hour * 60 + minute) * 60;
    seconds(year, month, day, second).map_or(When::Unknown, When::Minute)
}

/// The moment `second` of a day. None when there is no such day.
fn seconds(year: i64, month: i64, day: i64, second: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || day < 1 {
        return None;
    }
    let days = days_to(year, month, day);
    (date_of(days * DAY) == (year, month, day)).then_some(days * DAY + second)
}

/// The days from the beginning of 1970 to a day, as Howard Hinnant counts them: years begin in March, so
/// that the day which not every year has is the last one.
fn days_to(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// Year, month and day of a moment.
fn date_of(seconds: i64) -> (i64, i64, i64) {
    let days = seconds.div_euclid(DAY) + 719_468;
    let (era, of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let years = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * years + years / 4 - years / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = years + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// The moment that is written `20270101120000`, with a fraction or without.
pub(crate) fn seconds_of(digits: &[u8]) -> Option<i64> {
    let (digits, fraction) = digits.split_at_checked(14)?;
    if !digits.iter().all(u8::is_ascii_digit) || !matches!(fraction, [] | [b'.', ..]) {
        return None;
    }
    let two = |at: usize| small(&digits[at..at + 2], 2);
    let (hour, minute, second) = (two(8)?, two(10)?, two(12)?);
    // The 60th is one that is put in now and then.
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let second = (hour * 60 + minute) * 60 + second;
    seconds(small(&digits[..4], 4)?, two(4)?, two(6)?, second)
}

/// `seconds` as [`seconds_of`] reads it. Nobody has files from before the year 0 or after 9999.
pub(crate) fn digits_of(seconds: i64) -> String {
    let (year, month, day) = date_of(seconds);
    let second = seconds.rem_euclid(DAY);
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    format!("{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noon on the first day of 2027.
    const NOW: i64 = 1_798_804_800;

    fn at(text: &str) -> i64 {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_digit).collect();
        let mut digits = digits;
        digits.resize(14, b'0');
        seconds_of(&digits).unwrap()
    }

    fn item(line: Line) -> Item {
        match line {
            Line::Item(item) => item,
            other => panic!("{other:?}"),
        }
    }

    fn listed(line: &[u8]) -> Item {
        item(read_list(line, NOW))
    }

    #[test]
    fn digits_are_a_moment_and_back() {
        assert_eq!(seconds_of(b"19700101000000"), Some(0));
        assert_eq!(seconds_of(b"20270101120000"), Some(NOW));
        assert_eq!(seconds_of(b"20240229235959"), Some(1_709_251_199));
        // A fraction, which not every server has; and a leap second, which no clock here knows.
        assert_eq!(seconds_of(b"20270101120000.999"), Some(NOW));
        assert_eq!(seconds_of(b"20161231235960"), Some(1_483_228_800));
        for odd in [
            &b"20270229000000"[..],
            b"20271301000000",
            b"20270100000000",
            b"20270101240000",
            b"20270101126000",
            b"20270101000061",
            b"2027010112000",
            b"2027-01-01T1200",
            b"19100101000000x",
            b"",
        ] {
            assert_eq!(seconds_of(odd), None, "{}", String::from_utf8_lossy(odd));
        }
        for seconds in [0, NOW, 951_782_400, 1_709_251_199, 4_107_542_400, -1] {
            assert_eq!(seconds_of(digits_of(seconds).as_bytes()), Some(seconds));
        }
        assert_eq!(digits_of(NOW), "20270101120000");
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "it is one table")]
    fn a_listing_of_every_shape_is_read() {
        use EntryKind::{Dir, File, Other, Symlink};

        let clock = |text| When::Minute(at(text));
        let day = |text| When::Day(at(text) + NOON);
        for (line, name, kind, size, when) in [
            // What `ls -l` writes, which most servers copy.
            (
                &b"-rw-r--r--   1 teacher  staff      1234 Dec 24 09:30 plan.txt"[..],
                &b"plan.txt"[..],
                File,
                1234,
                clock("2026-12-24 09:30"),
            ),
            (
                b"drwxr-xr-x    2 1000     1000         4096 Feb 29  2024 old days",
                b"old days",
                Dir,
                0,
                day("2024-02-29"),
            ),
            (
                b"-rw-r--r-- 1 0 0 7 Jan  1 12:00   three blanks first ",
                b"  three blanks first ",
                File,
                7,
                clock("2027-01-01 12:00"),
            ),
            // Tomorrow on the server is not a year ago.
            (
                b"-rw-r--r-- 1 0 0 7 Jan  2 08:00 x",
                b"x",
                File,
                7,
                clock("2027-01-02 08:00"),
            ),
            (
                b"-rw-r--r-- 1 0 0 7 Jan  3 08:00 x",
                b"x",
                File,
                7,
                clock("2026-01-03 08:00"),
            ),
            // There was no such day in the last twelve months.
            (
                b"-rw-r--r-- 1 0 0 7 Feb 29 08:00 x",
                b"x",
                File,
                7,
                When::Unknown,
            ),
            (
                b"-rw-r--r-- 1 0 0 7 Jun 31  2024 x",
                b"x",
                File,
                7,
                When::Unknown,
            ),
            // Without a group, with an access list, with a label of SELinux, with flags of macOS.
            (
                b"-rw-r--r--   1 teacher      1234 Dec 24 09:30 a",
                b"a",
                File,
                1234,
                clock("2026-12-24 09:30"),
            ),
            (
                b"drwxrwx---+  3 teacher staff 96 Dec 24 09:30 b",
                b"b",
                Dir,
                0,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rwsr-xr-t. 1 root root 5 Dec 24 09:30 c",
                b"c",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rw-r--r--@ 1 teacher staff 5 Dec 24 09:30 d",
                b"d",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            // Groups of Windows have blanks in them.
            (
                b"-rw-rw-rw- 1 SCHOOL+kim Domain Users 99 Dec 24 09:30 e",
                b"e",
                File,
                99,
                clock("2026-12-24 09:30"),
            ),
            // A name that looks like a date is still the name.
            (
                b"-rw-r--r-- 1 u g 1 Dec 24 09:30 7 Dec 24 09:31 f",
                b"7 Dec 24 09:31 f",
                File,
                1,
                clock("2026-12-24 09:30"),
            ),
            // Links, one to a name with an arrow in it, and one whose own name has one.
            (
                b"lrwxrwxrwx 1 u g 6 Dec 24 09:30 now -> ../old",
                b"now",
                Symlink,
                0,
                clock("2026-12-24 09:30"),
            ),
            (
                b"lrwxrwxrwx 1 u g 3 Dec 24 09:30 a -> b -> c/d",
                b"a -> b",
                Symlink,
                0,
                clock("2026-12-24 09:30"),
            ),
            (
                b"lrwxrwxrwx 1 u g 9 Dec 24 09:30 a -> b -> c/de",
                b"a",
                Symlink,
                0,
                clock("2026-12-24 09:30"),
            ),
            (
                b"crw-rw-rw- 1 root root 1,   3 Dec 24 09:30 null",
                b"null",
                Other,
                0,
                clock("2026-12-24 09:30"),
            ),
            (
                b"srwxr-xr-x 1 u g 0 Dec 24 09:30 socket",
                b"socket",
                Other,
                0,
                clock("2026-12-24 09:30"),
            ),
            // The day first; numbers; with seconds; with a year and a clock.
            (
                b"-rw-r--r-- 1 u g 5 24 Dec 09:30 g",
                b"g",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rw-r--r-- 1 u g 5 2026-12-24 09:30 h",
                b"h",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rw-r--r-- 1 u g 5 2026-12-24 09:30:59.123456789 +0900 i",
                b"i",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rw-r--r-- 1 u g 5 Dec 24 09:30:12 2025 j",
                b"j",
                File,
                5,
                clock("2025-12-24 09:30"),
            ),
            // The months of a Korean system, in UTF-8 and in CP949.
            (
                b"-rw-r--r-- 1 u g 5 12\xEC\x9B\x94 24 09:30 k",
                b"k",
                File,
                5,
                clock("2026-12-24 09:30"),
            ),
            (
                b"-rw-r--r-- 1 u g 5  8\xBF\xF9  5  2025 \xB1\xB9\xBE\xEE",
                b"\xB1\xB9\xBE\xEE",
                File,
                5,
                day("2025-08-05"),
            ),
            (
                b"-rw-r--r-- 1 u g 18446744073709551615 Dec 24 09:30 l",
                b"l",
                File,
                u64::MAX,
                clock("2026-12-24 09:30"),
            ),
            // Windows, as IIS writes it.
            (
                b"12-24-26  09:30PM                 1234 plan.txt",
                b"plan.txt",
                File,
                1234,
                clock("2026-12-24 21:30"),
            ),
            (
                b"12-24-2026  12:05AM       <DIR>          My Files",
                b"My Files",
                Dir,
                0,
                clock("2026-12-24 00:05"),
            ),
            (
                b"02-29-24  12:05PM       <DIR>          m",
                b"m",
                Dir,
                0,
                clock("2024-02-29 12:05"),
            ),
            (
                b"12/24/99  23:30       1,234,567 n",
                b"n",
                File,
                1_234_567,
                clock("1999-12-24 23:30"),
            ),
            (
                b"2026-12-24  09:30    <JUNCTION>     All Users",
                b"All Users",
                Symlink,
                0,
                clock("2026-12-24 09:30"),
            ),
            (b"24-12-26  09:30AM       5 o", b"o", File, 5, When::Unknown),
        ] {
            let text = String::from_utf8_lossy(line);
            let item = listed(line);
            assert_eq!(item.name, name, "{text}");
            assert_eq!((item.kind, item.size), (kind, size), "{text}");
            assert_eq!(item.when, when, "{text}");
        }
        assert_eq!(
            listed(b"lrwxrwxrwx 1 u g 3 Dec 24 09:30 a -> b -> c/d").target,
            Some(b"c/d".to_vec())
        );
        assert_eq!(listed(b"lrwxrwxrwx 1 u g 3 Dec 24 09:30 a").target, None);
    }

    #[test]
    fn facts_are_read_however_they_are_written() {
        use EntryKind::{Dir, File, Other, Symlink};

        let exact = When::Exact(at("2026-12-24 09:30:15"));
        for (line, name, kind, size, when) in [
            (
                &b"type=file;size=12;modify=20261224093015; a b"[..],
                &b"a b"[..],
                File,
                12,
                exact,
            ),
            (
                b"Type=Dir;Modify=20261224093015.123;Perm=el;UNIX.mode=0755; b;c",
                b"b;c",
                Dir,
                0,
                exact,
            ),
            (
                b"size=12;type=file; x=1; y",
                b"x=1; y",
                File,
                12,
                When::Unknown,
            ),
            (
                b"type=file;size=0;modify=20270229000000;  c",
                b" c",
                File,
                0,
                When::Unknown,
            ),
            (
                b"type=OS.unix=slink:/a b;c;size=4; d",
                b"d",
                Symlink,
                0,
                When::Unknown,
            ),
            (b"type=OS.unix=symlink; e", b"e", Symlink, 0, When::Unknown),
            (b"type=OS.unix=chr-1/3; f", b"f", Other, 0, When::Unknown),
            (b"size=5; g", b"g", File, 5, When::Unknown),
            (b"unique=1; h", b"h", Other, 0, When::Unknown),
            (b"type=file;size=-1; i", b"i", File, 0, When::Unknown),
        ] {
            let text = String::from_utf8_lossy(line);
            let item = item(read_facts(line));
            assert_eq!(item.name, name, "{text}");
            assert_eq!((item.kind, item.size), (kind, size), "{text}");
            assert_eq!(item.when, when, "{text}");
        }
        let link = item(read_facts(b"type=OS.unix=slink:../old;size=4; d"));
        assert_eq!(link.target, Some(b"../old".to_vec()));
        for itself in [
            &b"type=cdir;modify=20261224093015; /a"[..],
            b"Type=pdir; ..",
        ] {
            assert_eq!(read_facts(itself), Line::Itself);
        }
        for odd in [
            &b"type=file;size=12"[..],
            b"no facts at all",
            b"",
            b"type=file; ",
        ] {
            assert_eq!(read_facts(odd), Line::Unread);
        }
    }

    #[test]
    fn what_is_no_item_is_not_made_one() {
        for nothing in [
            &b""[..],
            b"total 48",
            b"Total 0",
            b"  ",
            // The sum of a Korean system, in UTF-8 and in CP949.
            b"\xED\x95\xA9\xEA\xB3\x84 48",
            b"\xC7\xD5\xB0\xE8 0",
        ] {
            let text = String::from_utf8_lossy(nothing);
            assert_eq!(read_list(nothing, NOW), Line::Nothing, "{text}");
        }
        for folder in [
            &b"drwxr-xr-x 2 u g 4096 Dec 24 09:30 ."[..],
            b"drwxr-xr-x 2 u g 4096 Dec 24 09:30 ..",
            b"12-24-26  09:30PM       <DIR>          ..",
        ] {
            assert_eq!(read_list(folder, NOW), Line::Itself);
        }
        for odd in [
            &b"ls: cannot open directory"[..],
            b"-rw-r--r-- 1 u g 5 Dec 24 09:30",
            b"-rw-r--r-- 1 u g 5 Dec 24 09:30 ",
            b"-rw-r--r-- 1 u g big Dec 24 09:30 x",
            b"-rw-r--r-- 1 u g 99999999999999999999 Dec 24 09:30 x",
            b"12-24-26  09:30PM",
            b"12-24-26  09:30PM  <WHAT>  x",
            b"-rw-r--r--",
            b"\xFF\xFE\x00",
            b"error 48",
            b"\xC7\xD5\xB0\xE8",
            b"\xC7\xD5\xB0\xE8 4x",
            b"\xC7\xD5\xB0\xE8 48 x",
        ] {
            let text = String::from_utf8_lossy(odd);
            assert_eq!(read_list(odd, NOW), Line::Unread, "{text}");
        }
    }

    #[test]
    fn a_time_without_a_zone_waits_for_it() {
        let file = listed(b"-rw-r--r-- 1 u g 5 Dec 24 09:30 x");
        assert_eq!(file.entry(None).modified, None);
        let nine_hours_ahead = file.entry(Some(9 * 3600)).modified.unwrap();
        let since = nine_hours_ahead.duration_since(UNIX_EPOCH).unwrap();
        assert_eq!(since.as_secs(), at("2026-12-24 00:30").unsigned_abs());
        // A day is the same one nearly everywhere.
        let old = listed(b"-rw-r--r-- 1 u g 5 Dec 24  2020 x");
        assert!(old.entry(None).modified.is_some());
        assert_eq!(old.entry(None).modified, old.entry(Some(9 * 3600)).modified);
    }

    #[test]
    fn the_zone_is_learned_from_one_file() {
        let listed = at("2026-12-24 09:30");
        for (told, offset) in [
            ("2026-12-24 00:30:59", Some(9 * 3600)),
            ("2026-12-24 14:30:01", Some(-5 * 3600)),
            ("2026-12-24 04:00:30", Some(5 * 3600 + 1800)),
            ("2026-12-24 03:45:30", Some(5 * 3600 + 2700)),
            ("2026-12-24 09:30:00", Some(0)),
            // Somebody has written it in between.
            ("2026-12-24 09:37:30", None),
            ("2026-12-27 00:30:00", None),
        ] {
            assert_eq!(offset_of(listed, at(told)), offset, "{told}");
        }
    }

    /// Numbers that look like chance and are the same each time.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % end as u64).unwrap()
        }
    }

    #[test]
    fn broken_listings_do_no_harm() {
        const WHOLE: [&[u8]; 8] = [
            b"-rw-r--r--   1 teacher  staff      1234 Dec 24 09:30 plan.txt",
            b"drwxr-xr-x    2 1000     1000         4096 Feb 29  2024 old days",
            b"lrwxrwxrwx 1 u g 3 Dec 24 09:30 a -> b -> c/d",
            b"-rw-r--r-- 1 u g 5 2026-12-24 09:30:59.123456789 +0900 i",
            b"12-24-26  09:30PM                 1234 plan.txt",
            b"12-24-2026  12:05AM       <DIR>          My Files",
            b"type=OS.unix=slink:/a b;c;size=4; d",
            b"Type=Dir;Modify=20261224093015.123;Perm=el;UNIX.mode=0755; b;c",
        ];
        const ODD: &[u8] = b"\0\r\n ;=:->.,0123456789<>dlM\xFF\xC7";
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        for round in 0..20_000 {
            let mut line = WHOLE[round % WHOLE.len()].to_vec();
            for _ in 0..=dice.below(4) {
                let at = dice.below(line.len().max(1)).min(line.len());
                match dice.below(4) {
                    0 if at < line.len() => line[at] = ODD[dice.below(ODD.len())],
                    1 if at < line.len() => drop(line.remove(at)),
                    2 => line.insert(at, ODD[dice.below(ODD.len())]),
                    _ => line.truncate(at),
                }
            }
            for read in [read_list(&line, NOW), read_facts(&line)] {
                if let Line::Item(item) = read {
                    assert_ne!(item.name, b"");
                    assert!(line.windows(item.name.len()).any(|part| part == item.name));
                    let _: (Entry, Entry) = (item.entry(None), item.entry(Some(-43_200)));
                }
            }
        }
    }
}
