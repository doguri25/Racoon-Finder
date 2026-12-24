//! A date and a time as the system writes them (I18N-03): the patterns [`rf_platform::region`] gives,
//! read once, and a time written by them.
//!
//! A pattern with something this does not know (the name of a month, an era) is refused whole
//! ([`Pattern::new`]): a date in the app's own form is right, and one that lacks a part is not.

use jiff::civil::{DateTime, Weekday};
use rf_platform::Region;

/// The short date and the short time of a system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    date: Vec<Part>,
    time: Vec<Part>,
}

/// A part of a pattern. `padded`: with two digits at least.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part {
    Text(String),
    Year,
    /// Its last two digits.
    ShortYear,
    Month {
        padded: bool,
    },
    Day {
        padded: bool,
    },
    /// The names of the days, from Monday on.
    Weekday(Vec<String>),
    /// From 0 to 23.
    Hour {
        padded: bool,
    },
    /// From 1 to 12, with the [`Part::Half`] of the day.
    HalfHour {
        padded: bool,
    },
    Minute,
    Second,
    /// What the hours before noon are called, and those after.
    Half(String, String),
}

impl Pattern {
    /// The patterns of `region`; `None` when they say something this does not know, or do not say
    /// which day, hour and minute it is.
    pub fn new(region: &Region) -> Option<Pattern> {
        let date = parts(&region.date, region)?;
        let time = parts(&region.time, region)?;
        let once = |parts: &[Part], is_it: fn(&Part) -> bool| {
            parts.iter().filter(|part| is_it(part)).count() == 1
        };
        let days = once(&date, |part| matches!(part, Part::Year | Part::ShortYear))
            && once(&date, |part| matches!(part, Part::Month { .. }))
            && once(&date, |part| matches!(part, Part::Day { .. }))
            && !date.iter().any(|part| part.is_of() == Some(Of::Time));
        let whole = once(&time, |part| matches!(part, Part::Hour { .. }));
        let half = once(&time, |part| matches!(part, Part::HalfHour { .. }));
        // An hour from 1 to 12 alone is one of two.
        let hours = if half {
            !whole
                && time
                    .iter()
                    .any(|part| matches!(part, Part::Half(am, pm) if am != pm))
        } else {
            whole
        };
        let times = hours
            && once(&time, |part| matches!(part, Part::Minute))
            && !time.iter().any(|part| part.is_of() == Some(Of::Day));
        (days && times).then_some(Pattern { date, time })
    }

    /// `at`, its date and its time: `2026-12-24 오후 3:05`.
    pub fn write(&self, at: DateTime) -> String {
        let mut text = written(&self.date, at);
        text.push(' ');
        text.push_str(&self.write_time(at));
        text
    }

    /// The time of the day of `at`: `오후 3:05`.
    pub fn write_time(&self, at: DateTime) -> String {
        written(&self.time, at)
    }
}

/// What a part tells of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Day,
    Time,
}

impl Part {
    /// Whether it tells the day or the time of the day; a text tells neither.
    fn is_of(&self) -> Option<Of> {
        match self {
            Part::Text(_) => None,
            Part::Hour { .. }
            | Part::HalfHour { .. }
            | Part::Minute
            | Part::Second
            | Part::Half(..) => Some(Of::Time),
            Part::Year
            | Part::ShortYear
            | Part::Month { .. }
            | Part::Day { .. }
            | Part::Weekday(_) => Some(Of::Day),
        }
    }
}

/// `at` as `parts` say.
fn written(parts: &[Part], at: DateTime) -> String {
    let number = |number: i16, digits: usize| format!("{number:0digits$}");
    let short =
        |number: i8, padded: bool| format!("{number:0digits$}", digits = usize::from(padded) + 1);
    let mut text = String::new();
    for part in parts {
        match part {
            Part::Text(said) => text.push_str(said),
            Part::Year => text.push_str(&number(at.year(), 4)),
            Part::ShortYear => text.push_str(&number(at.year().rem_euclid(100), 2)),
            Part::Month { padded } => text.push_str(&short(at.month(), *padded)),
            Part::Day { padded } => text.push_str(&short(at.day(), *padded)),
            Part::Weekday(names) => {
                text.push_str(names.get(place(at.weekday())).map_or("", String::as_str));
            }
            Part::Hour { padded } => text.push_str(&short(at.hour(), *padded)),
            Part::HalfHour { padded } => {
                let hour = (at.hour() + 11) % 12 + 1;
                text.push_str(&short(hour, *padded));
            }
            Part::Minute => text.push_str(&short(at.minute(), true)),
            Part::Second => text.push_str(&short(at.second(), true)),
            Part::Half(am, pm) => text.push_str(if at.hour() < 12 { am } else { pm }),
        }
    }
    text
}

/// Where the name of `day` is, from Monday on.
fn place(day: Weekday) -> usize {
    usize::from(day.to_monday_zero_offset().unsigned_abs())
}

/// The parts of `pattern`, in the letters of Unicode; `None` for a letter this does not know.
fn parts(pattern: &str, region: &Region) -> Option<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::new();
    let say = |parts: &mut Vec<Part>, said: &str| match parts.last_mut() {
        Some(Part::Text(text)) => text.push_str(said),
        _ => parts.push(Part::Text(said.to_owned())),
    };
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if c == '\'' {
            let (said, after) = quoted(&rest[1..])?;
            say(&mut parts, &said);
            rest = after;
            continue;
        }
        let run = rest.len() - rest.trim_start_matches(c).len();
        let (letters, after) = rest.split_at(run);
        rest = after;
        if !c.is_ascii_alphabetic() {
            say(&mut parts, letters);
            continue;
        }
        let days = |names: &Vec<String>| (names.len() == 7).then(|| Part::Weekday(names.clone()));
        let padded = letters.len() == 2;
        parts.push(match letters {
            "y" | "yyyy" => Part::Year,
            "yy" => Part::ShortYear,
            "M" | "MM" => Part::Month { padded },
            "d" | "dd" => Part::Day { padded },
            "E" | "EE" | "EEE" => days(&region.days)?,
            "EEEE" => days(&region.long_days)?,
            "H" | "HH" => Part::Hour { padded },
            "h" | "hh" => Part::HalfHour { padded },
            "mm" => Part::Minute,
            "ss" => Part::Second,
            "a" => Part::Half(region.am.clone(), region.pm.clone()),
            _ => return None,
        });
    }
    Some(parts)
}

/// The text of a pattern that starts after a `'`, up to the `'` that ends it, and what is after that. Two
/// of them are one, in such a text and outside (`text` starts with the second then).
fn quoted(text: &str) -> Option<(String, &str)> {
    if let Some(after) = text.strip_prefix('\'') {
        return Some(("'".to_owned(), after));
    }
    let mut said = String::new();
    let mut rest = text;
    loop {
        let (before, after) = rest.split_once('\'')?;
        said.push_str(before);
        let Some(more) = after.strip_prefix('\'') else {
            return Some((said, after));
        };
        said.push('\'');
        rest = more;
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    /// A system that writes its dates by `date` and its times by `time`, in Korean.
    pub(crate) fn korean(date: &str, time: &str) -> Region {
        let named = |names: [&str; 7]| names.map(str::to_owned).to_vec();
        Region {
            date: date.to_owned(),
            time: time.to_owned(),
            am: "오전".to_owned(),
            pm: "오후".to_owned(),
            days: named(["월", "화", "수", "목", "금", "토", "일"]),
            long_days: named([
                "월요일",
                "화요일",
                "수요일",
                "목요일",
                "금요일",
                "토요일",
                "일요일",
            ]),
            group: ",".to_owned(),
            groups: [3, 3],
            decimal: ".".to_owned(),
        }
    }

    /// Five past three in the afternoon of a Thursday, as the patterns write it.
    fn shown(date: &str, time: &str) -> Option<String> {
        let at = jiff::civil::date(2026, 12, 24).at(15, 5, 7, 0);
        Pattern::new(&korean(date, time)).map(|pattern| pattern.write(at))
    }

    #[test]
    fn the_short_dates_of_common_regions() {
        for (date, time, expected) in [
            ("yyyy-MM-dd", "a h:mm", "2026-12-24 오후 3:05"),
            ("y. M. d.", "a h:mm", "2026. 12. 24. 오후 3:05"),
            ("M/d/yyyy", "h:mm a", "12/24/2026 3:05 오후"),
            ("dd.MM.yyyy", "HH:mm", "24.12.2026 15:05"),
            ("d/M/yy", "H:mm:ss", "24/12/26 15:05:07"),
            ("yyyy-MM-dd EEE", "HH:mm", "2026-12-24 목 15:05"),
            (
                "yyyy년 M월 d일 EEEE",
                "a hh:mm",
                "2026년 12월 24일 목요일 오후 03:05",
            ),
        ] {
            assert_eq!(
                shown(date, time).as_deref(),
                Some(expected),
                "{date} {time}"
            );
        }
    }

    #[test]
    fn midnight_and_noon_are_twelve() {
        let pattern = Pattern::new(&korean("yyyy-MM-dd", "a h:mm")).unwrap();
        let at = |hour| pattern.write_time(date(2026, 1, 2).at(hour, 0, 0, 0));
        let shown = [0, 1, 11, 12, 13, 23].map(at);
        let expected = [
            "오전 12:00",
            "오전 1:00",
            "오전 11:00",
            "오후 12:00",
            "오후 1:00",
            "오후 11:00",
        ];
        assert_eq!(shown, expected);
    }

    #[test]
    fn a_text_between_quotes_is_kept() {
        let long = shown("yyyy'년' M'월' d'일'", "H'시 'mm'분'");
        assert_eq!(long.as_deref(), Some("2026년 12월 24일 15시 05분"));
        assert_eq!(
            shown("d ''yy MM", "HH 'o''clock' mm").as_deref(),
            Some("24 '26 12 15 o'clock 05")
        );
        assert_eq!(shown("yyyy-MM-dd 'de", "HH:mm"), None, "no end");
    }

    /// Better a date in the app's own form than one that lacks a part, or says it wrong.
    #[test]
    fn what_is_not_known_is_refused() {
        for (date, time) in [
            ("d MMM yyyy", "HH:mm"),
            ("yyyy-MM-dd gg", "HH:mm"),
            ("yyyy-MM", "HH:mm"),
            ("MM-dd", "HH:mm"),
            ("yyyy-MM-dd dd", "HH:mm"),
            ("yyyy-MM-dd HH", "HH:mm"),
            ("", "HH:mm"),
            ("yyyy-MM-dd", ""),
            ("yyyy-MM-dd", "HH"),
            ("yyyy-MM-dd", "H:m"),
            // Which three o'clock?
            ("yyyy-MM-dd", "h:mm"),
            ("yyyy-MM-dd", "B h:mm"),
            ("yyyy-MM-dd", "HH:mm d"),
        ] {
            assert_eq!(shown(date, time), None, "{date} {time}");
        }
        let nameless = Region {
            am: String::new(),
            pm: String::new(),
            ..korean("yyyy-MM-dd", "h:mm a")
        };
        assert_eq!(Pattern::new(&nameless), None);
    }
}
