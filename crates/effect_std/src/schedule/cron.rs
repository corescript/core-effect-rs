use std::error::Error;
use std::fmt;
use std::str::FromStr;
use std::time::SystemTime;

use super::calendar::{self, Date, MINUTES_PER_DAY};
use super::cron_field::{DAY_OF_MONTH, DAY_OF_WEEK, HOUR, MINUTE, MONTH};

/// How far ahead [`Cron::next_after`] searches: 400 Gregorian years, after which the calendar,
/// weekdays included, repeats exactly.
const SEARCH_DAYS: i64 = 146_097;

/// A cron expression with Vixie cron semantics, evaluated in UTC.
///
/// Five whitespace-separated fields: minute (`0`–`59`), hour (`0`–`23`), day of month
/// (`1`–`31`), month (`1`–`12` or `JAN`–`DEC`), and day of week (`0`–`7` or `SUN`–`SAT`, where
/// both `0` and `7` are Sunday). Each field is `*`, a value, a range `a-b`, a stepped `*/n`,
/// `a/n` (from `a` to the field's maximum), or `a-b/n`, or a comma-separated list of those. Names
/// are case-insensitive.
///
/// When both day fields are restricted, an instant matches if either does: `0 0 13 * FRI` runs on
/// every 13th and every Friday. When one of them starts with `*`, as in `*/2`, both must match.
///
/// ```
/// use std::time::{Duration, SystemTime};
/// use effect_std::Cron;
///
/// let quarter_hours: Cron = "*/15 * * * *".parse()?;
/// // 1_700_000_000 s after the epoch is 2023-11-14T22:13:20Z.
/// let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
/// let next = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100);
/// assert_eq!(quarter_hours.next_after(now), Some(next));
/// # Ok::<(), effect_std::CronParseError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u64,
    months: u64,
    days: Option<u64>,
    weekdays: Option<u64>,
    both_days: bool,
}

/// A field of a cron expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CronField {
    /// The minute, `0`–`59`.
    Minute,
    /// The hour, `0`–`23`.
    Hour,
    /// The day of the month, `1`–`31`.
    DayOfMonth,
    /// The month, `1`–`12` or `JAN`–`DEC`.
    Month,
    /// The day of the week, `0`–`7` or `SUN`–`SAT`.
    DayOfWeek,
}

/// Why a cron expression could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum CronParseError {
    /// The expression does not have exactly five whitespace-separated fields.
    FieldCount {
        /// How many fields it has.
        found: usize,
    },
    /// A field is malformed or out of its range.
    InvalidField {
        /// Which field.
        field: CronField,
        /// The field's text.
        text: String,
    },
}

impl Cron {
    /// Parses a five-field cron expression.
    ///
    /// # Errors
    ///
    /// Returns [`CronParseError::FieldCount`] when the expression does not have five fields, and
    /// [`CronParseError::InvalidField`] for the first field that is malformed or out of range.
    pub fn parse(expression: &str) -> Result<Self, CronParseError> {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        let &[minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(CronParseError::FieldCount { found: fields.len() });
        };
        let minutes = MINUTE.parse(minute)?;
        let hours = HOUR.parse(hour)?;
        let days = DAY_OF_MONTH.parse(day)?;
        let months = MONTH.parse(month)?;
        let weekdays = DAY_OF_WEEK.parse(weekday)?;
        Ok(Self {
            minutes: minutes.values.unwrap_or_else(|| MINUTE.all()),
            hours: hours.values.unwrap_or_else(|| HOUR.all()),
            months: months.values.unwrap_or_else(|| MONTH.all()),
            days: days.values,
            weekdays: weekdays.values,
            both_days: days.starts_with_star || weekdays.starts_with_star,
        })
    }

    /// The first instant strictly after `after` that the expression matches, at the start of
    /// its minute; `None` when it never matches again, as with `0 0 30 2 *`.
    #[must_use]
    pub fn next_after(&self, after: SystemTime) -> Option<SystemTime> {
        let mut minute = calendar::minutes_from_time(after)?.checked_add(1)?;
        let last_day = minute.div_euclid(MINUTES_PER_DAY) + SEARCH_DAYS;
        loop {
            let day = minute.div_euclid(MINUTES_PER_DAY);
            if day > last_day {
                return None;
            }
            let date = calendar::date_from_days(day);
            let hour = minute.rem_euclid(MINUTES_PER_DAY) / 60;
            minute = if !allows(self.months, date.month) {
                calendar::days_from_date(first_of_next_month(date)) * MINUTES_PER_DAY
            } else if !self.day_matches(date.day, calendar::weekday(day)) {
                (day + 1) * MINUTES_PER_DAY
            } else if !allows(self.hours, hour) {
                day * MINUTES_PER_DAY + (hour + 1) * 60
            } else if !allows(self.minutes, minute.rem_euclid(60)) {
                minute + 1
            } else {
                return calendar::time_from_minutes(minute);
            };
        }
    }

    /// Whether a day with this day of the month and of the week matches, by Vixie cron's rule.
    fn day_matches(&self, day: i64, weekday: i64) -> bool {
        match (self.days, self.weekdays) {
            (None, None) => true,
            (Some(days), None) => allows(days, day),
            (None, Some(weekdays)) => allows(weekdays, weekday),
            (Some(days), Some(weekdays)) if self.both_days => {
                allows(days, day) && allows(weekdays, weekday)
            }
            (Some(days), Some(weekdays)) => allows(days, day) || allows(weekdays, weekday),
        }
    }
}

/// Whether `value`'s bit is set in `values`.
fn allows(values: u64, value: i64) -> bool {
    let bit = u32::try_from(value).ok().and_then(|value| 1_u64.checked_shl(value));
    bit.is_some_and(|bit| values & bit != 0)
}

/// The first day of the month after `date`'s.
fn first_of_next_month(date: Date) -> Date {
    if date.month == 12 {
        Date { year: date.year + 1, month: 1, day: 1 }
    } else {
        Date { year: date.year, month: date.month + 1, day: 1 }
    }
}

impl FromStr for Cron {
    type Err = CronParseError;

    fn from_str(expression: &str) -> Result<Self, CronParseError> {
        Self::parse(expression)
    }
}

impl fmt::Display for CronField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Minute => "minute",
            Self::Hour => "hour",
            Self::DayOfMonth => "day-of-month",
            Self::Month => "month",
            Self::DayOfWeek => "day-of-week",
        })
    }
}

impl fmt::Display for CronParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FieldCount { found } => {
                write!(f, "a cron expression has 5 fields, but this one has {found}")
            }
            Self::InvalidField { field, text } => write!(f, "invalid {field} field `{text}`"),
        }
    }
}

impl Error for CronParseError {}
