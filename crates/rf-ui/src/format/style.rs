//! How the windows write dates, numbers and sizes (I18N-03): the app's own form, or the system's
//! ([`rf_platform::region`]), as 보기 ▸ 설정 ▸ 날짜와 크기 says. The app takes one as it starts and at each
//! change of that ([`use_style`]), and every text that is made from then on is written so
//! ([`style`]).
//!
//! What is read by a program or in another place (the log of a job, the name of a file) is not written
//! by this.

#[cfg(test)]
use std::cell::RefCell;
use std::sync::Arc;
#[cfg(not(test))]
use std::sync::{LazyLock, PoisonError, RwLock};

use jiff::civil::DateTime;
use rf_platform::Region;

use super::Rounding;
use super::pattern::Pattern;
use crate::i18n::{number, t};
use crate::settings::{DateStyle, FormatSettings, SizeStyle};
use crate::words::text_cells;

/// How they are written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    sizes: SizeStyle,
    /// The system's patterns; `None` for the app's own form, `2026-12-24 15:05`.
    dates: Option<Pattern>,
    /// What parts the groups of digits, how many the last group has, and each one before it.
    group: String,
    groups: [u8; 2],
    decimal: String,
    /// How many cells the widest date takes.
    date_cells: usize,
}

impl Default for Style {
    /// The app's own form, which is also what it writes where the system says nothing.
    fn default() -> Style {
        Style {
            sizes: SizeStyle::Kb,
            dates: None,
            group: ",".to_owned(),
            groups: [3, 3],
            decimal: ".".to_owned(),
            date_cells: OWN_DATE_CELLS,
        }
    }
}

/// How many cells a date takes in the app's own form.
pub(super) const OWN_DATE_CELLS: usize = 16;

impl Style {
    /// What `settings` say, on a system that writes as `region` says.
    pub fn new(settings: FormatSettings, region: Option<&Region>) -> Style {
        let own = Style {
            sizes: settings.sizes,
            ..Style::default()
        };
        let Some(region) = region else {
            return own;
        };
        let system = settings.dates == DateStyle::System;
        let dates = system.then(|| Pattern::new(region)).flatten();
        Style {
            date_cells: dates.as_ref().map_or(OWN_DATE_CELLS, widest),
            dates,
            group: region.group.clone(),
            groups: region.groups,
            decimal: region.decimal.clone(),
            ..own
        }
    }

    /// `at`, by a clock on a wall: its date and its time.
    pub fn date_time(&self, at: DateTime) -> String {
        match &self.dates {
            Some(pattern) => pattern.write(at),
            None => at.strftime("%Y-%m-%d %H:%M").to_string(),
        }
    }

    /// The time of the day of `at`.
    pub fn time(&self, at: DateTime) -> String {
        match &self.dates {
            Some(pattern) => pattern.write_time(at),
            None => at.strftime("%H:%M").to_string(),
        }
    }

    /// `number` in groups of digits: `1,258,291`.
    pub fn number(&self, number: u64) -> String {
        let digits = number.to_string();
        let [last, before] = self.groups.map(usize::from);
        if last == 0 || before == 0 || digits.len() <= last {
            return digits;
        }
        let (head, tail) = digits.split_at(digits.len() - last);
        let mut text = String::with_capacity(digits.len() * 2);
        for (i, digit) in head.char_indices() {
            if i > 0 && (head.len() - i).is_multiple_of(before) {
                text.push_str(&self.group);
            }
            text.push(digit);
        }
        text.push_str(&self.group);
        text.push_str(tail);
        text
    }

    /// The number that `text` begins with, written as [`Style::number`] does or without groups: its
    /// digits, those after its decimal mark, and what comes after it in `text`. `None` when a mark is not
    /// where this style has it: `1,5` is no `15`, wherever a comma means `1.5`.
    pub fn read_number<'a>(&self, text: &'a str) -> Option<(String, String, &'a str)> {
        let mut groups = vec![String::new()];
        let mut part = None;
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let mut after = &rest[c.len_utf8()..];
            if c.is_ascii_digit() {
                part.as_mut()
                    .or(groups.last_mut())
                    .into_iter()
                    .for_each(|digits: &mut String| digits.push(c));
            } else if let Some(more) = strip_mark(rest, &self.decimal)
                && part.is_none()
            {
                part = Some(String::new());
                after = more;
            } else if let Some(more) = strip_mark(rest, &self.group)
                && part.is_none()
                // The space before a unit parts no digits.
                && (!c.is_whitespace() || more.starts_with(|c: char| c.is_ascii_digit()))
            {
                groups.push(String::new());
                after = more;
            } else if ['.', ','].contains(&c) {
                return None;
            } else {
                break;
            }
            rest = after;
        }
        let fits = |[last, before]: [u8; 2]| {
            let [last, before] = [last, before].map(usize::from);
            let (first, others) = groups.split_first()?;
            let (end, middle) = others.split_last()?;
            let fits = (1..=before).contains(&first.len())
                && middle.iter().all(|group| group.len() == before)
                && end.len() == last;
            fits.then_some(())
        };
        if groups.len() > 1 && fits(self.groups).or_else(|| fits([3, 3])).is_none() {
            return None;
        }
        Some((groups.concat(), part.unwrap_or_default(), rest))
    }

    /// `bytes` in the largest unit that keeps the number below the next: `1.4 MB`, `214 KB`.
    pub fn size(&self, bytes: u64, rounding: Rounding) -> String {
        let (step, units) = units(self.sizes);
        if bytes < step {
            return t("size-bytes", &[("bytes", number(bytes))]);
        }
        let (bytes, step) = (u128::from(bytes), u128::from(step));
        let mut unit = step;
        let mut index = 0;
        // The number goes to the message as the text it shows (`1.4`, `214`).
        let in_unit = |key: &str, size: String| t(key, &[("size", size.into())]);
        loop {
            let key = units[index];
            let tenths = rounding.divide(bytes * 10, unit);
            if tenths < 100 {
                let whole = tenths / 10;
                return match tenths % 10 {
                    0 => in_unit(key, whole.to_string()),
                    part => in_unit(key, format!("{whole}{}{part}", self.decimal)),
                };
            }
            let whole = rounding.divide(bytes, unit);
            if whole < step || index == units.len() - 1 {
                let whole = u64::try_from(whole).unwrap_or(u64::MAX);
                return in_unit(key, self.number(whole));
            }
            unit *= step;
            index += 1;
        }
    }

    /// How many bytes `kb` has, as the user types it: what this style writes with that name.
    pub fn thousand(&self) -> u64 {
        units(self.sizes).0
    }

    /// How many cells the widest date takes ([`text_cells`]).
    pub fn date_cells(&self) -> usize {
        self.date_cells
    }
}

/// `text` after the mark `mark` that it begins with. Any space is one that parts groups, and so is any
/// apostrophe: there are several, and the keys have one.
fn strip_mark<'a>(text: &'a str, mark: &str) -> Option<&'a str> {
    let first = mark.chars().next()?;
    if first.is_whitespace() {
        return text.strip_prefix(char::is_whitespace);
    }
    if ['\'', '\u{2019}'].contains(&first) {
        return text.strip_prefix(['\'', '\u{2019}']);
    }
    text.strip_prefix(mark)
}

/// How many bytes the first unit of `sizes` has, each one after it that many of the one before, and the
/// messages of the units.
fn units(sizes: SizeStyle) -> (u64, [&'static str; 4]) {
    const DECIMAL: [&str; 4] = ["size-kb", "size-mb", "size-gb", "size-tb"];
    const BINARY: [&str; 4] = ["size-kib", "size-mib", "size-gib", "size-tib"];
    match sizes {
        SizeStyle::Kb => (1024, DECIMAL),
        SizeStyle::Kib => (1024, BINARY),
        SizeStyle::Decimal => (1000, DECIMAL),
    }
}

/// How many cells the widest date by `pattern` takes: the names of the days and of the halves of the day
/// differ.
fn widest(pattern: &Pattern) -> usize {
    let days = (20..27).flat_map(|day| [10, 22].map(|hour| (day, hour)));
    let cells = days.map(|(day, hour)| {
        let at = jiff::civil::date(2026, 12, day).at(hour, 58, 58, 0);
        text_cells(&pattern.write(at))
    });
    cells.max().unwrap_or(OWN_DATE_CELLS)
}

#[cfg(not(test))]
static STYLE: LazyLock<RwLock<Arc<Style>>> = LazyLock::new(RwLock::default);

// The unit tests run side by side in one process: each has a style of its own.
#[cfg(test)]
thread_local! {
    static STYLE: RefCell<Arc<Style>> = RefCell::default();
}

/// How the windows write now.
pub fn style() -> Arc<Style> {
    #[cfg(not(test))]
    let style = Arc::clone(&STYLE.read().unwrap_or_else(PoisonError::into_inner));
    #[cfg(test)]
    let style = STYLE.with_borrow(Arc::clone);
    style
}

/// The windows write by `style` from now on. What was written before stays, until the windows make it
/// again (`Controller::reword`). Says whether that is another one than before.
pub fn use_style(style: Style) -> bool {
    let style = Arc::new(style);
    #[cfg(not(test))]
    let before = std::mem::replace(
        &mut *STYLE.write().unwrap_or_else(PoisonError::into_inner),
        Arc::clone(&style),
    );
    #[cfg(test)]
    let before = STYLE.replace(Arc::clone(&style));
    before != style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{format_size, grouped};

    fn sizes(sizes: SizeStyle) -> Style {
        let settings = FormatSettings {
            sizes,
            ..FormatSettings::default()
        };
        Style::new(settings, None)
    }

    #[test]
    fn sizes_in_each_unit() {
        for (bytes, expected) in [
            (1_536, ["1.5 KB", "1.5 KiB", "1.5 KB"]),
            (1_000_000, ["977 KB", "977 KiB", "1 MB"]),
            (1_000, ["1,000 바이트", "1,000 바이트", "1 KB"]),
            (999, ["999 바이트"; 3]),
            (1_047_000, ["1,022 KB", "1,022 KiB", "1 MB"]),
            (5_000_000_000, ["4.7 GB", "4.7 GiB", "5 GB"]),
            (
                u64::MAX,
                ["16,777,216 TB", "16,777,216 TiB", "18,446,744 TB"],
            ),
        ] {
            let styles = [SizeStyle::Kb, SizeStyle::Kib, SizeStyle::Decimal].map(sizes);
            let shown = styles.map(|style| style.size(bytes, Rounding::Nearest));
            assert_eq!(shown, expected, "{bytes}");
        }
    }

    /// A region that writes numbers with `group`, in `groups`, and `decimal`.
    fn region(group: &str, groups: [u8; 2], decimal: &str) -> Region {
        Region {
            date: "dd.MM.yyyy".to_owned(),
            time: "HH:mm".to_owned(),
            group: group.to_owned(),
            groups,
            decimal: decimal.to_owned(),
            ..Region::default()
        }
    }

    #[test]
    fn numbers_are_grouped_as_the_region_does() {
        let numbers = [7, 1_000, 12_345, 123_456, 1_234_567, 1_234_567_890];
        for (region, expected) in [
            (
                region(",", [3, 3], "."),
                [
                    "7",
                    "1,000",
                    "12,345",
                    "123,456",
                    "1,234,567",
                    "1,234,567,890",
                ],
            ),
            (
                region(".", [3, 3], ","),
                [
                    "7",
                    "1.000",
                    "12.345",
                    "123.456",
                    "1.234.567",
                    "1.234.567.890",
                ],
            ),
            (
                region(",", [3, 2], "."),
                [
                    "7",
                    "1,000",
                    "12,345",
                    "1,23,456",
                    "12,34,567",
                    "1,23,45,67,890",
                ],
            ),
            (
                region(",", [0, 0], "."),
                ["7", "1000", "12345", "123456", "1234567", "1234567890"],
            ),
        ] {
            let style = Style::new(FormatSettings::default(), Some(&region));
            assert_eq!(numbers.map(|number| style.number(number)), expected);
        }
        let german = Style::new(
            sizes(SizeStyle::Kb).settings(),
            Some(&region(".", [3, 3], ",")),
        );
        assert_eq!(german.size(1_536, Rounding::Nearest), "1,5 KB");
    }

    impl Style {
        /// The settings it is by, but for the dates.
        fn settings(&self) -> FormatSettings {
            FormatSettings {
                sizes: self.sizes,
                ..FormatSettings::default()
            }
        }
    }

    /// What the windows write is what they read.
    #[test]
    fn a_size_that_was_written_is_read_again() {
        let regions = [
            region(",", [3, 3], "."),
            region(".", [3, 3], ","),
            region("\u{a0}", [3, 3], ","),
            region("\u{2019}", [3, 3], "."),
            region(",", [3, 2], "."),
            region("", [0, 0], ","),
        ];
        for region in regions {
            for sizes in [SizeStyle::Kb, SizeStyle::Kib, SizeStyle::Decimal] {
                let settings = FormatSettings {
                    sizes,
                    ..FormatSettings::default()
                };
                use_style(Style::new(settings, Some(&region)));
                let step = style().thousand();
                for (bytes, exact) in [
                    (999, 999),
                    (step * 3 / 2, step * 3 / 2),
                    (step * step * 23 / 10 + 5, step * step * 23 / 10),
                    (1_023 * 1_000 * 1_000, 0),
                    (step.pow(4) * 1_500, step.pow(4) * 1_500),
                    (step.pow(4) * 1_234_567, step.pow(4) * 1_234_567),
                ] {
                    let shown = format_size(bytes);
                    let read = crate::search::read_size(&shown, 1);
                    let read = read.unwrap_or_else(|| panic!("{shown} is not read"));
                    assert_eq!(format_size(read), shown);
                    if exact != 0 {
                        assert!(read.abs_diff(exact) <= 1, "{shown} is {read}, not {exact}");
                    }
                }
            }
        }
        use_style(Style::default());
    }

    #[test]
    fn dates_are_the_system_s_unless_the_user_wants_the_app_s_own() {
        let at = jiff::civil::date(2026, 12, 4).at(15, 5, 0, 0);
        let with = |dates, region: Option<&Region>| {
            let settings = FormatSettings {
                dates,
                ..FormatSettings::default()
            };
            let style = Style::new(settings, region);
            (style.date_time(at), style.time(at), style.date_cells())
        };
        let own = ("2026-12-04 15:05".to_owned(), "15:05".to_owned(), 16);
        let german = region(".", [3, 3], ",");
        let system = with(DateStyle::System, Some(&german));
        assert_eq!(
            system,
            ("04.12.2026 15:05".to_owned(), "15:05".to_owned(), 16)
        );
        assert_eq!(with(DateStyle::Iso, Some(&german)), own);
        assert_eq!(with(DateStyle::System, None), own);
        // One that cannot be read.
        let odd = Region {
            date: "d MMM yyyy".to_owned(),
            ..german
        };
        assert_eq!(with(DateStyle::System, Some(&odd)), own);
        let korean = Region {
            date: "yyyy-MM-dd".to_owned(),
            time: "a h:mm".to_owned(),
            am: "오전".to_owned(),
            pm: "오후".to_owned(),
            ..odd
        };
        let shown = with(DateStyle::System, Some(&korean));
        assert_eq!(
            shown,
            (
                "2026-12-04 오후 3:05".to_owned(),
                "오후 3:05".to_owned(),
                21
            )
        );
    }

    #[test]
    fn what_is_written_follows_the_style() {
        assert_eq!(
            (format_size(1_536), grouped(1_000)),
            ("1.5 KB".into(), "1,000".into())
        );
        assert!(use_style(sizes(SizeStyle::Kib)));
        assert!(!use_style(sizes(SizeStyle::Kib)), "the same again");
        assert_eq!(format_size(1_536), "1.5 KiB");
        assert!(use_style(Style::default()));
    }
}
