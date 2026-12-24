//! How the user's system writes dates, times and numbers (I18N-03): the patterns and marks of 설정 ▸
//! 국가 또는 지역 on Windows and of 언어 및 지역 on macOS, with what the user changed there. Read
//! only.

#![cfg_attr(
    any(windows, target_os = "macos"),
    allow(
        unsafe_code,
        reason = "`GetLocaleInfoEx` and a constant of Foundation, each call with its own SAFETY note"
    )
)]

/// How the system writes them. The patterns are of Unicode's letters (`y M d E H h m s a`, a text of
/// its own between `'`), on Windows too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    /// The short date: `yyyy-MM-dd`, `y. M. d.`. Empty where the system counts its years otherwise than
    /// the Gregorian calendar (the Buddhist one, the Japanese eras).
    pub date: String,
    /// The short time: `a h:mm`, `HH:mm`.
    pub time: String,
    /// What `a` stands for: `오전` and `오후`, `AM` and `PM`.
    pub am: String,
    pub pm: String,
    /// The days of the week from Monday on, as `E` and as `EEEE` writes them (`목`, `목요일`).
    pub days: Vec<String>,
    pub long_days: Vec<String>,
    /// What parts the groups of digits of a large number (`,`), how many digits the last group has, and
    /// how many each one before it; 0 for no groups.
    pub group: String,
    pub groups: [u8; 2],
    /// What is before the part of a number below one: `.`.
    pub decimal: String,
}

/// How this user's system writes them; `None` where it does not say (Linux), or not all of it. Quick:
/// the system has it in memory.
pub fn region() -> Option<Region> {
    let mut region = system::region()?;
    // The system's narrow spaces are missing in some fonts.
    for text in [&mut region.group, &mut region.date, &mut region.time] {
        *text = text.replace(['\u{202f}', '\u{2009}'], "\u{a0}");
    }
    Some(region)
}

/// Windows' pattern `pattern` in Unicode's letters: the half of the day is `tt` there, and a day of the
/// week `ddd` or `dddd`. The other letters are the same, but for `t` alone, the first letter of the
/// half, and `g`, the era: they stay, and mean nothing.
#[cfg_attr(not(windows), allow(dead_code, reason = "Windows' own"))]
fn unicode(pattern: &str) -> String {
    let mut made = String::with_capacity(pattern.len());
    let mut quoted = false;
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        let run = rest.len() - rest.trim_start_matches(c).len();
        let count = run / c.len_utf8();
        if c == '\'' {
            quoted ^= count % 2 == 1;
        }
        match (c, count) {
            ('t', 2) if !quoted => made.push('a'),
            ('d', 3) if !quoted => made.push_str("EEE"),
            ('d', 4) if !quoted => made.push_str("EEEE"),
            _ => made.push_str(&rest[..run]),
        }
        rest = &rest[run..];
    }
    made
}

/// What Windows' `3;2;0` says: how many digits the last group has, and how many each one before it.
#[cfg_attr(not(windows), allow(dead_code, reason = "Windows' own"))]
fn group_sizes(text: &str) -> [u8; 2] {
    let mut sizes = text.split(';').map(|size| size.trim().parse().unwrap_or(0));
    let last = sizes.next().unwrap_or(0);
    let before = sizes.next().filter(|size| *size > 0).unwrap_or(last);
    [last, before]
}

#[cfg(windows)]
mod system {
    use windows::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_ICALENDARTYPE, LOCALE_SABBREVDAYNAME1, LOCALE_SAM,
        LOCALE_SDAYNAME1, LOCALE_SDECIMAL, LOCALE_SGROUPING, LOCALE_SPM, LOCALE_SSHORTDATE,
        LOCALE_SSHORTTIME, LOCALE_STHOUSAND,
    };
    use windows::core::PCWSTR;

    use super::{Region, group_sizes, unicode};

    /// The calendars that count as the Gregorian one does, whatever the language of its names.
    const GREGORIAN: [&str; 6] = ["1", "2", "9", "10", "11", "12"];

    pub(super) fn region() -> Option<Region> {
        let calendar = of_user(LOCALE_ICALENDARTYPE)?;
        let date = if GREGORIAN.contains(&calendar.as_str()) {
            unicode(&of_user(LOCALE_SSHORTDATE)?)
        } else {
            String::new()
        };
        let days = |first: u32| (first..first + 7).map(of_user).collect::<Option<Vec<_>>>();
        Some(Region {
            date,
            time: unicode(&of_user(LOCALE_SSHORTTIME)?),
            am: of_user(LOCALE_SAM).unwrap_or_default(),
            pm: of_user(LOCALE_SPM).unwrap_or_default(),
            days: days(LOCALE_SABBREVDAYNAME1).unwrap_or_default(),
            long_days: days(LOCALE_SDAYNAME1).unwrap_or_default(),
            group: of_user(LOCALE_STHOUSAND)?,
            groups: group_sizes(&of_user(LOCALE_SGROUPING)?),
            decimal: of_user(LOCALE_SDECIMAL)?,
        })
    }

    /// The text `kind` of the user's own locale, with what they changed of it.
    fn of_user(kind: u32) -> Option<String> {
        // The longest, a pattern of a date, has 80 at most.
        let mut text = [0u16; 128];
        // SAFETY: the name is null, which means the user's own locale (`LOCALE_NAME_USER_DEFAULT`), and
        // the call writes no more than the buffer it is given holds.
        let length = unsafe { GetLocaleInfoEx(PCWSTR::null(), kind, Some(&mut text)) };
        // The length counts the null at the end; 0 is a failure.
        let length = usize::try_from(length).ok()?.checked_sub(1)?;
        String::from_utf16(text.get(..length)?).ok()
    }
}

#[cfg(target_os = "macos")]
mod system {
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_foundation::{
        NSArray, NSCalendarIdentifierGregorian, NSDateFormatter, NSDateFormatterStyle,
        NSNumberFormatter, NSNumberFormatterStyle, NSString,
    };

    use super::Region;

    pub(super) fn region() -> Option<Region> {
        autoreleasepool(|_| {
            let pattern = |date, time| {
                let formatter = NSDateFormatter::new();
                formatter.setDateStyle(date);
                formatter.setTimeStyle(time);
                formatter.dateFormat().to_string()
            };
            let formatter = NSDateFormatter::new();
            // SAFETY: a constant string of Foundation, there for as long as the app runs.
            let gregorian = unsafe { NSCalendarIdentifierGregorian };
            let date = if formatter
                .calendar()
                .calendarIdentifier()
                .isEqualToString(gregorian)
            {
                let short = pattern(
                    NSDateFormatterStyle::ShortStyle,
                    NSDateFormatterStyle::NoStyle,
                );
                // The Finder shows whole years, where the short date has their last two digits.
                if short.contains("yy") && !short.contains("yyy") {
                    short.replace("yy", "y")
                } else {
                    short
                }
            } else {
                String::new()
            };
            let numbers = NSNumberFormatter::new();
            numbers.setNumberStyle(NSNumberFormatterStyle::DecimalStyle);
            let groups = if numbers.usesGroupingSeparator() {
                let last = u8::try_from(numbers.groupingSize()).unwrap_or(0);
                let before = u8::try_from(numbers.secondaryGroupingSize()).unwrap_or(0);
                [last, if before > 0 { before } else { last }]
            } else {
                [0, 0]
            };
            Some(Region {
                date,
                time: pattern(
                    NSDateFormatterStyle::NoStyle,
                    NSDateFormatterStyle::ShortStyle,
                ),
                am: formatter.AMSymbol().to_string(),
                pm: formatter.PMSymbol().to_string(),
                days: from_monday(&formatter.shortWeekdaySymbols()),
                long_days: from_monday(&formatter.weekdaySymbols()),
                group: numbers.groupingSeparator().to_string(),
                groups,
                decimal: numbers.decimalSeparator().to_string(),
            })
        })
    }

    /// The names of the days, which come from Sunday on.
    fn from_monday(names: &Retained<NSArray<NSString>>) -> Vec<String> {
        let mut names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        if !names.is_empty() {
            names.rotate_left(1);
        }
        names
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use super::Region;

    pub(super) fn region() -> Option<Region> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_of_windows_is_put_in_the_letters_of_unicode() {
        assert_eq!(unicode("tt h:mm"), "a h:mm");
        assert_eq!(unicode("yyyy-MM-dd ddd"), "yyyy-MM-dd EEE");
        assert_eq!(unicode("dddd, d MMMM yyyy"), "EEEE, d MMMM yyyy");
        // What is between quotes stays, and so does what has no letter there.
        assert_eq!(unicode("H'tt'mm"), "H'tt'mm");
        assert_eq!(unicode("d''ddd''tt"), "d''EEE''a");
        assert_eq!(unicode("t h:mm gg"), "t h:mm gg");
        assert_eq!(unicode("yyyy년 M월 d일"), "yyyy년 M월 d일");
        assert_eq!(unicode(""), "");
    }

    #[test]
    fn the_groups_of_windows_are_read() {
        assert_eq!(group_sizes("3;0"), [3, 3]);
        assert_eq!(group_sizes("3;2;0"), [3, 2]);
        assert_eq!(group_sizes("0;0"), [0, 0]);
        assert_eq!(group_sizes("3"), [3, 3]);
        assert_eq!(group_sizes(""), [0, 0]);
    }

    /// Whatever the region of this system is: it says the least there is to say.
    #[test]
    fn the_system_says_how_it_writes() {
        let said = region();
        assert_eq!(said.is_some(), cfg!(any(windows, target_os = "macos")));
        let Some(region) = said else {
            return;
        };
        assert!(region.time.contains("mm"), "{region:?}");
        assert!(
            region.date.is_empty() || region.date.contains('d'),
            "{region:?}"
        );
        assert!(!region.decimal.is_empty(), "{region:?}");
        assert_eq!(
            (region.days.len(), region.long_days.len()),
            (7, 7),
            "{region:?}"
        );
        assert!(!region.group.contains('\u{202f}'));
    }
}
