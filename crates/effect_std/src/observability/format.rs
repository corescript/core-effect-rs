//! The logfmt line [`LogEntry`] displays as, which [`StderrLogger`](crate::StderrLogger) writes.

use std::fmt::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::observability::entry::LogEntry;

impl fmt::Display for LogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("timestamp=")?;
        write_timestamp(f, self.timestamp())?;
        write!(f, " level={} fiber={}", self.level(), self.fiber_id())?;
        if !self.message().is_empty() {
            f.write_str(" message=")?;
            write_value(f, self.message())?;
        }
        if let Some(cause) = self.cause() {
            f.write_str(" cause=")?;
            write_value(f, cause)?;
        }
        for span in self.spans() {
            f.write_char(' ')?;
            write_label(f, span.label())?;
            let elapsed = self.timestamp().duration_since(span.start()).unwrap_or_default();
            write!(f, "={}ms", elapsed.as_millis())?;
        }
        for (key, value) in self.annotations() {
            f.write_char(' ')?;
            write_label(f, key)?;
            f.write_char('=')?;
            write_value(f, value)?;
        }
        Ok(())
    }
}

const SECONDS_PER_DAY: i64 = 86_400;

/// Writes `time` as an RFC 3339 UTC timestamp with milliseconds.
fn write_timestamp(out: &mut impl Write, time: SystemTime) -> fmt::Result {
    let (seconds, millis) = unix_time(time);
    let (year, month, day) = civil_date(seconds.div_euclid(SECONDS_PER_DAY));
    let second_of_day = seconds.rem_euclid(SECONDS_PER_DAY);
    let (hour, minute, second) =
        (second_of_day / 3600, second_of_day / 60 % 60, second_of_day % 60);
    write!(out, "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Whole seconds since the Unix epoch, rounded down, and the milliseconds past them.
fn unix_time(time: SystemTime) -> (i64, u32) {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (i64::try_from(after.as_secs()).unwrap_or(i64::MAX), after.subsec_millis()),
        Err(error) => {
            let before = error.duration();
            let seconds = i64::try_from(before.as_secs()).map_or(i64::MIN, |seconds| -seconds);
            match before.subsec_nanos() {
                0 => (seconds, 0),
                nanos => (seconds.saturating_sub(1), (1_000_000_000 - nanos) / 1_000_000),
            }
        }
    }
}

/// Whether `ch` would end a logfmt key or value, or the line.
fn separates(ch: char) -> bool {
    ch.is_whitespace() || ch.is_control() || ch == '=' || ch == '"'
}

/// Writes `label` as a logfmt key: whitespace, control characters, `=`, and `"` become `_`.
fn write_label(out: &mut impl Write, label: &str) -> fmt::Result {
    label.chars().try_for_each(|ch| out.write_char(if separates(ch) { '_' } else { ch }))
}

/// Writes `value` as a logfmt value, quoted and escaped when it is empty or holds whitespace,
/// control characters, `=`, or `"`.
fn write_value(out: &mut impl Write, value: &str) -> fmt::Result {
    if !value.is_empty() && !value.chars().any(separates) {
        return out.write_str(value);
    }
    out.write_char('"')?;
    for ch in value.chars() {
        match ch {
            '"' => out.write_str("\\\"")?,
            '\\' => out.write_str("\\\\")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            ch if ch.is_control() => write!(out, "\\u{:04x}", u32::from(ch))?,
            ch => out.write_char(ch)?,
        }
    }
    out.write_char('"')
}

/// The proleptic Gregorian `(year, month, day)` of `days` since 1970-01-01: Howard Hinnant's
/// `civil_from_days`, which counts 400-year eras from 0000-03-01 so leap days end each year.
fn civil_date(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 { month_from_march + 3 } else { month_from_march - 9 };
    (year_of_era + era * 400 + i64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{civil_date, write_label, write_timestamp, write_value};

    fn timestamp(time: SystemTime) -> String {
        let mut out = String::new();
        assert!(write_timestamp(&mut out, time).is_ok());
        out
    }

    fn value(text: &str) -> String {
        let mut out = String::new();
        assert!(write_value(&mut out, text).is_ok());
        out
    }

    fn label(text: &str) -> String {
        let mut out = String::new();
        assert!(write_label(&mut out, text).is_ok());
        out
    }

    #[test]
    fn timestamps_are_rfc3339_utc_with_milliseconds() {
        let after = |millis| UNIX_EPOCH + Duration::from_millis(millis);
        let before = |millis| UNIX_EPOCH - Duration::from_millis(millis);

        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(timestamp(after(1_796_068_779_428)), "2026-11-30T19:59:39.428Z");
        assert_eq!(timestamp(after(1_709_208_000_007)), "2024-02-29T12:00:00.007Z");
        assert_eq!(timestamp(before(500)), "1969-12-31T23:59:59.500Z");
        assert_eq!(timestamp(before(2_203_891_200_000)), "1900-03-01T00:00:00.000Z");
    }

    fn is_leap(year: i64) -> bool {
        year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
    }

    fn successor((year, month, day): (i64, i64, i64)) -> (i64, i64, i64) {
        let length = match month {
            2 if is_leap(year) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        match (day < length, month < 12) {
            (true, _) => (year, month, day + 1),
            (false, true) => (year, month + 1, 1),
            (false, false) => (year + 1, 1, 1),
        }
    }

    #[test]
    fn consecutive_days_are_consecutive_calendar_dates() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        let mut previous = civil_date(-1_000_000);
        for days in -999_999..=1_000_000 {
            let date = civil_date(days);
            assert_eq!(date, successor(previous), "day {days}");
            previous = date;
        }
    }

    #[test]
    fn values_are_quoted_only_when_they_would_break_the_line_format() {
        assert_eq!(value("plain"), "plain");
        assert_eq!(value(r"back\slash"), r"back\slash");
        assert_eq!(value(""), r#""""#);
        assert_eq!(value("two words"), r#""two words""#);
        assert_eq!(value("a=b"), r#""a=b""#);
        assert_eq!(value(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(value("line\nbreak\r\tend"), r#""line\nbreak\r\tend""#);
        assert_eq!(value("bell\u{7}"), r#""bell\u0007""#);
        assert_eq!(value(r#"both \ and ""#), r#""both \\ and \"""#);
    }

    #[test]
    fn labels_replace_the_characters_that_separate_fields() {
        assert_eq!(label("checkout"), "checkout");
        assert_eq!(label("my span"), "my_span");
        assert_eq!(label("a=b"), "a_b");
        assert_eq!(label("say\"\n"), "say__");
    }
}
