//! Moments as seconds since 1970 in UTC, and how the user's clock shows them.

use crate::log;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::*;
use windows::core::Result;

const UNIX_AS_FILETIME: i64 = 116_444_736_000_000_000;
const TICKS: i64 = 10_000_000;
pub const DAY: i64 = 24 * 60 * 60;

pub fn now() -> i64 {
    of(SystemTime::now())
}

pub fn of(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH);
    since.map_or(0, |t| t.as_secs() as i64)
}

/// Windows' own count, in tenths of microseconds since 1601.
pub fn in_windows(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH);
    since.map_or(0, |t| t.as_nanos() as i64 / 100) + UNIX_AS_FILETIME
}

/// On the user's clock.
pub fn local(at: i64) -> SYSTEMTIME {
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let ticks = at * TICKS + UNIX_AS_FILETIME;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let converted = unsafe {
        FileTimeToSystemTime(&file, &mut utc)
            .and_then(|()| SystemTimeToTzSpecificLocalTime(None, &utc, &mut local))
    };
    if let Err(e) = converted {
        log::debug(format!("the time {at} is unreadable: {e}"));
    }
    local
}

/// When the user's day began.
pub fn today() -> i64 {
    let midnight = || -> Result<i64> {
        let day = SYSTEMTIME {
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
            ..local(now())
        };
        let (mut utc, mut file) = (SYSTEMTIME::default(), FILETIME::default());
        unsafe {
            TzSpecificLocalTimeToSystemTime(None, &day, &mut utc)?;
            SystemTimeToFileTime(&utc, &mut file)?;
        }
        let ticks = (file.dwHighDateTime as i64) << 32 | file.dwLowDateTime as i64;
        Ok((ticks - UNIX_AS_FILETIME) / TICKS)
    };
    midnight().unwrap_or_else(|e| {
        log::debug(format!("no start of the day: {e}"));
        now() - DAY
    })
}

/// "19:20" today, "11/20 02:00" otherwise.
pub fn short(at: i64) -> String {
    let (t, today) = (local(at), local(now()));
    if (t.wYear, t.wMonth, t.wDay) == (today.wYear, today.wMonth, today.wDay) {
        clock(at)
    } else {
        dated(at)
    }
}

pub fn clock(at: i64) -> String {
    let t = local(at);
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

pub fn dated(at: i64) -> String {
    let t = local(at);
    format!("{}/{} {:02}:{:02}", t.wMonth, t.wDay, t.wHour, t.wMinute)
}

/// Reads "2026-12-19T09:08:07.123Z" and the same with an offset such as "+09:00"; without one it is UTC.
pub fn parse(text: &str) -> Option<i64> {
    let (date, time) = text.trim().split_once(['T', ' '])?;
    let mut date = date.splitn(3, '-').map(|n| n.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time, offset) = match time.find(['Z', 'z', '+', '-']) {
        Some(at) if time[at..].len() > 1 => {
            let sign = if time[at..].starts_with('-') { -1 } else { 1 };
            let rest = &time[at + 1..];
            let (hours, minutes) = rest.split_once(':').unwrap_or((rest, "0"));
            let minutes = hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?;
            (&time[..at], sign * minutes * 60)
        }
        Some(at) => (&time[..at], 0),
        None => (time, 0),
    };
    let mut time = time.splitn(3, ':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: f64 = time.next().unwrap_or("0").parse().ok()?;
    let days = days(year, month, day);
    Some(days * DAY + hour * 3600 + minute * 60 + second as i64 - offset)
}

/// Days since 1970, counting years from March so that the leap day comes last.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (era, month) = (year.div_euclid(400), (month + 9) % 12);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * month + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_with_and_without_an_offset() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("2024-02-29T12:00:00.5Z"), Some(1_709_208_000));
        assert_eq!(parse("2024-02-29T21:00:00+09:00"), Some(1_709_208_000));
        assert_eq!(parse("2024-02-29T12:00:00.123456"), Some(1_709_208_000));
        assert_eq!(parse("soon"), None);
        assert_eq!(parse("2024-13-01T00:00:00Z"), None);
    }

    #[test]
    fn the_day_began_less_than_a_day_ago() {
        // A day with a clock change is an hour longer.
        let since = now() - today();
        assert!((0..DAY + 3600).contains(&since), "{since}");
        let midnight = local(today());
        assert_eq!((midnight.wHour, midnight.wMinute), (0, 0));
    }
}
