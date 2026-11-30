//! Proleptic Gregorian calendar arithmetic in UTC, on whole minutes since the Unix epoch.
//!
//! The day conversions are Howard Hinnant's `days_from_civil` and `civil_from_days`.

use std::time::{Duration, SystemTime};

pub(super) const MINUTES_PER_DAY: i64 = 24 * 60;

const SECONDS_PER_MINUTE: u64 = 60;

/// A calendar date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Date {
    pub(super) year: i64,
    /// `1`–`12`.
    pub(super) month: i64,
    /// `1`–`31`.
    pub(super) day: i64,
}

/// The days since 1970-01-01 of `date`.
pub(super) fn days_from_date(date: Date) -> i64 {
    let year = if date.month <= 2 { date.year - 1 } else { date.year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = if date.month > 2 { date.month - 3 } else { date.month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + date.day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date `days` after 1970-01-01.
pub(super) fn date_from_days(days: i64) -> Date {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Date { year, month, day }
}

/// The day of the week `days` after 1970-01-01, a Thursday: `0` is Sunday.
pub(super) fn weekday(days: i64) -> i64 {
    (days + 4).rem_euclid(7)
}

/// The whole minutes since the epoch at `time`, rounded down; `None` beyond `i64` minutes.
pub(super) fn minutes_from_time(time: SystemTime) -> Option<i64> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs() / SECONDS_PER_MINUTE).ok(),
        Err(before) => {
            let before = before.duration();
            let whole = before.as_secs() / SECONDS_PER_MINUTE;
            let partial = before.as_secs() % SECONDS_PER_MINUTE != 0 || before.subsec_nanos() != 0;
            i64::try_from(whole + u64::from(partial)).ok().map(|minutes| -minutes)
        }
    }
}

/// The time `minutes` whole minutes after the epoch; `None` when `SystemTime` cannot hold it.
pub(super) fn time_from_minutes(minutes: i64) -> Option<SystemTime> {
    let offset = Duration::from_secs(minutes.unsigned_abs().checked_mul(SECONDS_PER_MINUTE)?);
    if minutes >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(offset)
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(offset)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::{
        Date, date_from_days, days_from_date, minutes_from_time, time_from_minutes, weekday,
    };

    #[test]
    fn known_dates_convert_both_ways() {
        let known = [
            (Date { year: 1970, month: 1, day: 1 }, 0),
            (Date { year: 2000, month: 2, day: 29 }, 11_016),
            (Date { year: 2024, month: 1, day: 1 }, 19_723),
            (Date { year: 1969, month: 12, day: 31 }, -1),
            (Date { year: 1900, month: 3, day: 1 }, -25_508),
        ];
        for (date, days) in known {
            assert_eq!(days_from_date(date), days, "{date:?}");
            assert_eq!(date_from_days(days), date, "{days}");
        }
    }

    #[test]
    fn every_day_of_four_centuries_round_trips_in_order() {
        let mut previous = date_from_days(-1);
        for days in 0..146_097 {
            let date = date_from_days(days);
            assert_eq!(days_from_date(date), days);
            let next_day = date.day == previous.day + 1 && date.month == previous.month;
            let next_month = date.day == 1 && (date.month == previous.month % 12 + 1);
            assert!(next_day || next_month, "{previous:?} then {date:?}");
            previous = date;
        }
    }

    #[test]
    fn weekdays_count_from_a_thursday_epoch() {
        assert_eq!(weekday(0), 4);
        assert_eq!(weekday(19_723), 1);
        assert_eq!(weekday(-4), 0);
    }

    #[test]
    fn minutes_round_down_on_both_sides_of_the_epoch() {
        let after = SystemTime::UNIX_EPOCH + Duration::from_secs(119);
        let before = SystemTime::UNIX_EPOCH - Duration::from_secs(61);
        let exact = SystemTime::UNIX_EPOCH - Duration::from_secs(120);
        assert_eq!(minutes_from_time(after), Some(1));
        assert_eq!(minutes_from_time(before), Some(-2));
        assert_eq!(minutes_from_time(exact), Some(-2));
        assert_eq!(time_from_minutes(-2), Some(exact));
        assert_eq!(time_from_minutes(1), Some(SystemTime::UNIX_EPOCH + Duration::from_secs(60)));
    }
}
