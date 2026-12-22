//! The ways archives keep a time.

use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;
use jiff::{Timestamp, civil};

/// `seconds` since 1970.
pub(crate) fn unix_time(seconds: i64) -> Option<SystemTime> {
    let by = Duration::from_secs(seconds.unsigned_abs());
    if seconds < 0 {
        SystemTime::UNIX_EPOCH.checked_sub(by)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(by)
    }
}

/// The time of the system at `at`. Windows has none before 1601, and an archive can say one: that
/// of the library itself would panic there.
pub(crate) fn system_time(at: Timestamp) -> Option<SystemTime> {
    let by = at.as_duration().unsigned_abs();
    if at < Timestamp::UNIX_EPOCH {
        SystemTime::UNIX_EPOCH.checked_sub(by)
    } else {
        SystemTime::UNIX_EPOCH.checked_add(by)
    }
}

/// `ticks` of 100 ns since 1601; `None` for none.
pub(crate) fn windows_time(ticks: u64) -> Option<SystemTime> {
    const TO_1970: u64 = 11_644_473_600;
    if ticks == 0 {
        return None;
    }
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - i64::try_from(TO_1970).ok()?;
    let rest = u32::try_from(ticks % 10_000_000).ok()? * 100;
    unix_time(seconds)?.checked_add(Duration::from_nanos(rest.into()))
}

/// The time as DOS kept it, and formats of its days: the wall clock where it was made, taken for the
/// one here.
pub(crate) fn dos_time(date: u16, time: u16) -> Option<SystemTime> {
    let part =
        |number: u16, shift: u32, bits: u32| i8::try_from(number >> shift & ((1 << bits) - 1));
    let year = i16::try_from(1980 + (date >> 9)).ok()?;
    let when = civil::DateTime::new(
        year,
        part(date, 5, 4).ok()?,
        part(date, 0, 5).ok()?,
        part(time, 11, 5).ok()?,
        part(time, 5, 6).ok()?,
        (part(time, 0, 5).ok()? * 2).min(59),
        0,
    )
    .ok()?;
    system_time(when.to_zoned(TimeZone::system()).ok()?.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_what_they_were() {
        assert_eq!(unix_time(0), Some(SystemTime::UNIX_EPOCH));
        assert_eq!(
            unix_time(-1),
            SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(1))
        );
        assert_eq!(windows_time(0), None);
        assert_eq!(
            windows_time(116_444_736_000_000_010),
            SystemTime::UNIX_EPOCH.checked_add(Duration::from_micros(1))
        );
        // 2024-03-05 13:14:16
        let (date, time) = ((44 << 9) | (3 << 5) | 5, (13 << 11) | (14 << 5) | 8);
        let when = civil::date(2024, 3, 5)
            .at(13, 14, 16, 0)
            .to_zoned(TimeZone::system())
            .expect("a time");
        assert_eq!(dos_time(date, time), Some(when.timestamp().into()));
        assert_eq!(system_time(when.timestamp()), Some(when.timestamp().into()));
        let half: Timestamp = "1969-12-31T23:59:59.5Z".parse().expect("a time");
        let before = SystemTime::UNIX_EPOCH.checked_sub(Duration::from_millis(500));
        assert_eq!(system_time(half), before);
        let old: Timestamp = "1500-01-01T00:00:00Z".parse().expect("a time");
        assert_eq!(system_time(old).is_none(), cfg!(windows));
        assert_eq!(dos_time(0, 0), None, "no month 0");
        assert_eq!(dos_time(u16::MAX, u16::MAX), None);
    }
}
