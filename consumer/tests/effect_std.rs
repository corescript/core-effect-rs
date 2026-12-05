//! The packaged `effect_std` API, used the way a downstream crate would.

use std::convert::Infallible;

use effect_std::{
    Cause, Concurrency, Cron, CronField, CronParseError, Defect, Effect, Effectful, Exit,
    NoRequirements, RunError, Schedule, ScheduleMetadata,
};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn effects_fibers_and_runtime_values_cross_threads() {
    assert_send_sync::<Effect<String, String, NoRequirements>>();
    assert_send_sync::<Cause<String>>();
    assert_send_sync::<Exit<u8, String>>();
    assert_send_sync::<RunError<String>>();
    assert_send_sync::<Schedule<u8, String, String, NoRequirements>>();
    assert_send_sync::<ScheduleMetadata<String, u8>>();
    assert_send_sync::<Cron>();
}

#[test]
fn schedules_retry_and_repeat_effects() {
    let failing: Effect<u8, String> = Effect::fail(String::from("busy"));
    let retried = failing.retry(Schedule::recurs(2).while_input(|meta| meta.input == "busy"));
    assert!(matches!(retried.run_sync(), Err(RunError::Fail(error)) if error == "busy"));

    let tick: Effect<u8, String> = Effect::succeed(1);
    assert_eq!(tick.repeat(Schedule::recurs(3)).run_sync().ok(), Some(3));
}

#[test]
fn cron_parse_errors_name_the_field() {
    let error: Box<dyn std::error::Error> = Box::new(CronParseError::FieldCount { found: 1 });
    assert!(!error.to_string().is_empty());
    assert!(matches!(
        Cron::parse("* * * * MON-"),
        Err(CronParseError::InvalidField { field: CronField::DayOfWeek, .. })
    ));
}

#[tokio::test]
async fn typed_failures_and_defects_reach_the_caller_as_run_errors() {
    let failed: Effect<u8, String> = Effect::fail(String::from("missing"));
    let died: Effect<u8, String> = Effect::die(Defect::new("bug"));

    assert!(matches!(failed.run().await, Err(RunError::Fail(error)) if error == "missing"));
    assert!(matches!(died.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn a_failure_with_a_defect_bypasses_typed_recovery() {
    let cause = Cause::fail("typed").combine(Cause::die(Defect::new("bug")));
    let recovered: Effect<u8, Infallible> =
        Effect::<u8, &str>::fail_cause(cause).catch(|_| Effect::succeed(0));

    assert!(matches!(recovered.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn generators_and_concurrency_compose() {
    let program: Effect<u32, String> = Effect::generator(|y| async move {
        let values = y
            .run(Effect::for_each(1..=3, |n| Effect::succeed(n * 2), Concurrency::Unbounded))
            .await;
        Ok(values.into_iter().sum())
    });
    assert_eq!(program.run().await.ok(), Some(12));
}
