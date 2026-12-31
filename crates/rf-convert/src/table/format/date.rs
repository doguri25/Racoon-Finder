//! Days and times. A workbook counts days, and a time is a part of one.

use std::fmt::Write as _;

use super::parse::Token;

/// The first day that no workbook has: that of the year 10000.
const END: f64 = 2_958_466.0;
/// How many days later 1904 begins than the day that is counted from otherwise.
const LATER: i32 = 1462;
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
// What a workbook itself says in Korean, whatever language the app is in: the days of the week from
// Sunday, each before the word for a day, and the halves of a day.
const KOREAN_DAYS: [char; 7] = ['일', '월', '화', '수', '목', '금', '토'];
const KOREAN_DAY: &str = "요일";
const KOREAN_HALVES: [&str; 2] = ["오전", "오후"];

/// A moment as a clock and a calendar show it.
struct Moment {
    year: i64,
    month: usize,
    day: i64,
    /// From Sunday.
    weekday: usize,
    /// Since the day began, in parts.
    parts: i64,
    /// All of them since the first day, or since something began.
    all: i64,
    /// How many of them a second has.
    second: i64,
}

/// Whether `tokens` show a day, and not only how long something took, or when on a day it was.
pub(super) fn has_day(tokens: &[Token]) -> bool {
    let is_day = |token: &Token| matches!(token, Token::Date('y' | 'm' | 'd' | 'a', _));
    tokens.iter().any(is_day)
}

/// The moment `value` as `tokens` show it; `None` when there is no such day.
pub(super) fn formatted(tokens: &[Token], korean: bool, value: f64, later: bool) -> Option<String> {
    let shift = if later { LATER } else { 0 };
    let day = value + f64::from(shift);
    if !(0.0..END).contains(&day) {
        return None;
    }
    // A day before the first has no hours in all.
    if value < 0.0 && tokens.iter().any(|token| matches!(token, Token::All(..))) {
        return None;
    }
    let digits = tokens.iter().map(|token| match token {
        Token::Part(digits) => *digits,
        _ => 0,
    });
    let digits = digits.max().unwrap_or(0);
    let mut moment = Moment::of(day, 10_i64.pow(u32::try_from(digits).ok()?))?;
    // How long something took does not depend on when the days begin.
    moment.all -= i64::from(shift) * 86_400 * moment.second;
    let half = tokens.iter().any(|token| matches!(token, Token::Half(_)));
    let mut shown = String::new();
    for token in tokens {
        moment.put(&mut shown, token, half, korean);
    }
    Some(shown)
}

impl Moment {
    /// The moment `value`, to one of the `second` parts of a second.
    fn of(value: f64, second: i64) -> Option<Moment> {
        let day = 86_400 * second;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "both are far below what is exact"
        )]
        let all = (value * day as f64).round() as i64;
        let (days, parts) = (all / day, all % day);
        // Workbooks have a 29 February in 1900, which there was not, so the days before it are one
        // off. Day 0 is that before the first of January.
        let (year, month, day_of_month) = match days {
            0 => (1900, 1, 0),
            60 => (1900, 2, 29),
            1..60 => calendar(days - 25_568),
            _ => calendar(days - 25_569),
        };
        Some(Moment {
            year,
            month,
            day: day_of_month,
            weekday: usize::try_from((days + 6) % 7).ok()?,
            parts,
            all,
            second,
        })
    }

    fn put(&self, shown: &mut String, token: &Token, half: bool, korean: bool) {
        let seconds = self.parts / self.second;
        let hour = seconds / 3600;
        let hour_shown = match (half, hour % 12) {
            (false, _) => hour,
            (true, 0) => 12,
            (true, hour) => hour,
        };
        let mut number = |value: i64, digits: usize| {
            let _ = write!(shown, "{value:0digits$}");
        };
        match token {
            Token::Date('y', 1..=2) => number(self.year % 100, 2),
            Token::Date('y', _) => number(self.year, 4),
            Token::Date('m', count @ 1..=2) => {
                number(i64::try_from(self.month).unwrap_or(0), *count);
            }
            Token::Date('m', count) => shown.push_str(match (MONTHS[self.month - 1], count) {
                (month, 3) => &month[..3],
                (month, 5) => &month[..1],
                (month, _) => month,
            }),
            Token::Date('d', count @ 1..=2) => number(self.day, *count),
            Token::Date('d', count) if !korean => {
                let day = DAYS[self.weekday];
                shown.push_str(if *count == 3 { &day[..3] } else { day });
            }
            Token::Date('d' | 'a', count) => {
                shown.push(KOREAN_DAYS[self.weekday]);
                if *count > 3 {
                    shown.push_str(KOREAN_DAY);
                }
            }
            Token::Date('h', count) => number(hour_shown, (*count).min(2)),
            Token::Date('n', count) => number(seconds / 60 % 60, *count),
            Token::Date(_, count) => number(seconds % 60, (*count).min(2)),
            Token::All(letter, count) => {
                let all = self.all / self.second;
                let of = match letter {
                    'h' => 3600,
                    'm' => 60,
                    _ => 1,
                };
                number(all / of, *count);
            }
            Token::Part(digits) => {
                // Another one may be shown to more digits.
                let mut part = self.parts % self.second;
                let mut second = self.second;
                while second > 10_i64.pow(u32::try_from(*digits).unwrap_or(0)) {
                    part /= 10;
                    second /= 10;
                }
                shown.push('.');
                let _ = write!(shown, "{part:0digits$}");
            }
            Token::Half(is_long) => {
                let is_after = usize::from(hour >= 12);
                shown.push_str(match (korean, is_long) {
                    (true, _) => KOREAN_HALVES[is_after],
                    (false, true) => ["AM", "PM"][is_after],
                    (false, false) => ["A", "P"][is_after],
                });
            }
            Token::Text(text) => shown.push_str(text),
            _ => {}
        }
    }
}

/// The year, month and day that is `days` after 1 January 1970.
fn calendar(days: i64) -> (i64, usize, i64) {
    // Years are counted from March here, so that the day that some have more is their last.
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    (year, usize::try_from(month).unwrap_or(1), day)
}
