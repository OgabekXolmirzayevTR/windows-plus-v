//! Which part of the history the popup shows.

use std::fmt;

use chrono::{Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Timelike};

pub const DAY_PRESETS: [u32; 5] = [1, 2, 3, 5, 10];
pub const DATETIME_FORMAT: &str = "%Y-%m-%d %H:%M";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Range {
    /// Like native Win+V: the 25 most recent items, plus pinned ones.
    #[default]
    WindowsLike,
    /// Everything copied in the last N days.
    Days(u32),
    /// Everything copied between two moments (unix ms, inclusive).
    Custom { from_ms: i64, to_ms: i64 },
}

impl Range {
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split(':');
        match parts.next()? {
            "windows" => Some(Range::WindowsLike),
            "days" => parts.next()?.parse().ok().filter(|d| *d > 0).map(Range::Days),
            "custom" => {
                let from_ms = parts.next()?.parse().ok()?;
                let to_ms = parts.next()?.parse().ok()?;
                Some(Range::Custom { from_ms, to_ms })
            }
            _ => None,
        }
    }

    /// Time window as (from, to) in unix ms; `None` for `WindowsLike`.
    pub fn bounds(&self, now_ms: i64) -> Option<(i64, i64)> {
        match *self {
            Range::WindowsLike => None,
            Range::Days(d) => Some((now_ms - d as i64 * 86_400_000, i64::MAX)),
            Range::Custom { from_ms, to_ms } => Some((from_ms.min(to_ms), from_ms.max(to_ms))),
        }
    }

    /// Index in the Settings combo box:
    /// 0 = like Windows, 1..=5 = day presets, 6 = custom.
    /// A day count that is not a preset (only possible by editing the DB) shows as 1 day.
    pub fn combo_index(&self) -> i32 {
        match *self {
            Range::WindowsLike => 0,
            Range::Days(d) => DAY_PRESETS
                .iter()
                .position(|p| *p == d)
                .map(|i| i as i32 + 1)
                .unwrap_or(1),
            Range::Custom { .. } => 6,
        }
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Range::WindowsLike => write!(f, "windows"),
            Range::Days(d) => write!(f, "days:{d}"),
            Range::Custom { from_ms, to_ms } => write!(f, "custom:{from_ms}:{to_ms}"),
        }
    }
}

/// Parse "YYYY-MM-DD HH:MM" (or just "YYYY-MM-DD") in local time.
/// A bare date means the start of that day; with `end` set it means the end of
/// that day, and "HH:MM" means the end of that minute (so "to 18:00" includes
/// everything copied at 18:00:xx).
pub fn parse_local(s: &str, end: bool) -> Option<i64> {
    let s = s.trim();
    let naive = match NaiveDateTime::parse_from_str(s, DATETIME_FORMAT) {
        Ok(t) if end => t.with_second(59)?.with_nanosecond(999_000_000)?,
        Ok(t) => t,
        Err(_) => {
            let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
            if end {
                d.and_hms_milli_opt(23, 59, 59, 999)?
            } else {
                d.and_hms_opt(0, 0, 0)?
            }
        }
    };
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.timestamp_millis()),
        LocalResult::None => None,
    }
}

pub fn format_local(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format(DATETIME_FORMAT).to_string())
        .unwrap_or_default()
}

/// Short label like "hozir", "5 daq oldin", "14:32", "kecha 14:32", "28.11 14:32".
pub fn relative_label(ms: i64, now_ms: i64) -> String {
    let diff = (now_ms - ms).max(0) / 1000;
    if diff < 60 {
        return "hozir".into();
    }
    if diff < 3600 {
        return format!("{} daq oldin", diff / 60);
    }
    let (Some(t), Some(now)) =
        (Local.timestamp_millis_opt(ms).single(), Local.timestamp_millis_opt(now_ms).single())
    else {
        return String::new();
    };
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("%H:%M").to_string(),
        1 => t.format("kecha %H:%M").to_string(),
        _ if now.format("%Y").to_string() == t.format("%Y").to_string() => {
            t.format("%d.%m %H:%M").to_string()
        }
        _ => t.format("%d.%m.%Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for r in [Range::WindowsLike, Range::Days(3), Range::Custom { from_ms: 5, to_ms: 9 }] {
            assert_eq!(Range::parse(&r.to_string()), Some(r));
        }
        assert_eq!(Range::parse("days:0"), None);
        assert_eq!(Range::parse("junk"), None);
    }

    #[test]
    fn combo_indexes() {
        assert_eq!(Range::WindowsLike.combo_index(), 0);
        assert_eq!(Range::Days(10).combo_index(), 5);
        assert_eq!(Range::Custom { from_ms: 0, to_ms: 1 }.combo_index(), 6);
    }

    #[test]
    fn parses_dates() {
        let a = parse_local("2026-12-01", false).unwrap();
        let b = parse_local("2026-12-01", true).unwrap();
        let c = parse_local("2026-12-01 10:30", false).unwrap();
        assert!(a < c && c < b);
        assert_eq!(format_local(c), "2026-12-01 10:30");
        let c_end = parse_local("2026-12-01 10:30", true).unwrap();
        assert_eq!(c_end - c, 59_999);
        assert!(parse_local("01.12.2026", false).is_none());
    }

    #[test]
    fn custom_bounds_are_ordered() {
        assert_eq!(Range::Custom { from_ms: 9, to_ms: 5 }.bounds(0), Some((5, 9)));
    }
}
