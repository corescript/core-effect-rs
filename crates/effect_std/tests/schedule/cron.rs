use std::time::{Duration, SystemTime};

use effect_std::{Cron, CronField, CronParseError, Effect, Effectful, Schedule};

use crate::support::{ManualClock, secs, start};

/// The instant `seconds` after the epoch; each test names the UTC date it stands for.
fn at(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

fn next(expression: &str, after: u64) -> Option<SystemTime> {
    let cron = Cron::parse(expression).expect("the expression is valid");
    cron.next_after(at(after))
}

#[test]
fn steps_and_ranges_select_minutes() {
    // 2024-01-01T00:06Z → 00:10Z → 00:30Z → 01:00Z.
    let expression = "0-10/5,30 * * * *";
    assert_eq!(next(expression, 1_704_067_560), Some(at(1_704_067_800)));
    assert_eq!(next(expression, 1_704_067_800), Some(at(1_704_069_000)));
    assert_eq!(next(expression, 1_704_069_000), Some(at(1_704_070_800)));
}

#[test]
fn the_next_instant_is_strictly_after_the_given_one() {
    // 2024-01-01T12:00:00Z → 2024-01-02T12:00Z; 2024-01-01T11:59:59Z → 12:00Z the same day.
    assert_eq!(next("0 12 * * *", 1_704_110_400), Some(at(1_704_196_800)));
    assert_eq!(next("0 12 * * *", 1_704_110_399), Some(at(1_704_110_400)));
}

#[test]
fn weekday_names_and_ranges_skip_the_weekend() {
    // Friday 2024-03-01T10:00Z → Monday 2024-03-04T09:00Z.
    assert_eq!(next("0 9 * * MON-FRI", 1_709_287_200), Some(at(1_709_542_800)));
    assert_eq!(next("0 9 * * mon-fri", 1_709_287_200), Some(at(1_709_542_800)));
}

#[test]
fn sunday_is_both_zero_and_seven() {
    // Monday 2024-09-02 → Sunday 2024-09-08; `5-7` is Friday 2024-09-06 through Sunday.
    assert_eq!(next("0 0 * * 0", 1_725_235_200), Some(at(1_725_753_600)));
    assert_eq!(next("0 0 * * 7", 1_725_235_200), Some(at(1_725_753_600)));
    assert_eq!(next("0 0 * * 5-7", 1_725_235_200), Some(at(1_725_580_800)));
}

#[test]
fn restricted_day_of_month_and_day_of_week_match_either() {
    // Saturday 2024-10-12 → Sunday the 13th (day of month) → Friday the 18th (day of week).
    assert_eq!(next("0 0 13 * FRI", 1_728_691_200), Some(at(1_728_777_600)));
    assert_eq!(next("0 0 13 * FRI", 1_728_777_600), Some(at(1_729_209_600)));
}

#[test]
fn a_day_field_starting_with_a_star_makes_both_day_fields_required() {
    // Sunday 2024-09-01: Monday the 2nd is even, so the first odd Monday is 2024-09-09.
    assert_eq!(next("0 0 */2 * MON", 1_725_148_800), Some(at(1_725_840_000)));
}

#[test]
fn an_unrestricted_day_of_week_leaves_the_day_of_month_alone() {
    // 2024-01-15 → 2024-02-01.
    assert_eq!(next("0 0 1 * *", 1_705_276_800), Some(at(1_706_745_600)));
}

#[test]
fn month_names_roll_over_into_the_next_year() {
    // 2024-06-15T12:00Z → 2025-01-01T04:30Z.
    assert_eq!(next("30 4 1 jan *", 1_718_452_800), Some(at(1_735_705_800)));
}

#[test]
fn leap_days_are_found_years_ahead() {
    // 2025-01-01 → 2028-02-29.
    assert_eq!(next("0 0 29 2 *", 1_735_689_600), Some(at(1_835_395_200)));
}

#[test]
fn expressions_that_never_match_have_no_next_instant() {
    assert_eq!(next("0 0 30 2 *", 1_735_689_600), None);
    assert_eq!(next("0 0 31 4,6 *", 1_735_689_600), None);
}

#[test]
fn malformed_expressions_name_the_offending_field() {
    assert_eq!(Cron::parse("* * * *"), Err(CronParseError::FieldCount { found: 4 }));
    assert_eq!(Cron::parse("* * * * * *"), Err(CronParseError::FieldCount { found: 6 }));
    let invalid = [
        ("60 * * * *", CronField::Minute, "60"),
        ("*/0 * * * *", CronField::Minute, "*/0"),
        ("*/60 * * * *", CronField::Minute, "*/60"),
        ("5-1 * * * *", CronField::Minute, "5-1"),
        ("1, * * * *", CronField::Minute, "1,"),
        ("* 24 * * *", CronField::Hour, "24"),
        ("* * 0 * *", CronField::DayOfMonth, "0"),
        ("* * * 13 *", CronField::Month, "13"),
        ("* * * FOO *", CronField::Month, "FOO"),
        ("* * * * 8", CronField::DayOfWeek, "8"),
        ("* * * * MON-", CronField::DayOfWeek, "MON-"),
    ];
    for (expression, field, text) in invalid {
        let expected = CronParseError::InvalidField { field, text: text.to_owned() };
        assert_eq!(Cron::parse(expression), Err(expected), "{expression}");
    }
    let message = Cron::parse("60 * * * *").err().map(|error| error.to_string());
    assert_eq!(message.as_deref(), Some("invalid minute field `60`"));
}

#[tokio::test]
async fn a_cron_schedule_sleeps_until_each_match_on_the_context_clock() {
    // The clock starts at 2023-11-14T22:13:20Z: the next quarter hours are 100 s and 1000 s away.
    let clock = ManualClock::starting_at(start());
    let schedule: Schedule<Duration> =
        Schedule::cron("*/15 * * * *").expect("the expression is valid").up_to(Some(2), None);
    let repeated = Effect::<(), std::convert::Infallible>::unit().repeat(schedule);
    let output = repeated.provide_context(clock.context()).run().await;

    assert_eq!(output.ok(), Some(secs(900)));
    assert_eq!(clock.sleeps(), vec![secs(100), secs(900)]);
}

#[tokio::test]
async fn a_cron_converts_into_the_schedule_from_cron_builds() {
    let clock = ManualClock::starting_at(start());
    let cron: Cron = "*/15 * * * *".parse().expect("the expression is valid");
    let schedule: Schedule<Duration> = Schedule::from(cron).up_to(Some(2), None);
    let repeated = Effect::<(), std::convert::Infallible>::unit().repeat(schedule);
    let output = repeated.provide_context(clock.context()).run().await;

    assert_eq!(output.ok(), Some(secs(900)));
    assert_eq!(clock.sleeps(), vec![secs(100), secs(900)]);
}

#[test]
fn invalid_cron_schedules_are_rejected_when_built() {
    let schedule: Result<Schedule<Duration>, _> = Schedule::cron("every minute");
    assert!(matches!(schedule, Err(CronParseError::FieldCount { found: 2 })));
}
