use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_std::{Cause, Defect, Effect, Effectful, NoRequirements, RunError, Schedule};

use crate::support::{ManualClock, StuckClock, secs, start};

/// A counter and an effect that bumps it, succeeding with the new count.
fn counter() -> (Arc<AtomicUsize>, Effect<usize, usize>) {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    (runs, Effect::sync(move || counted.fetch_add(1, Ordering::SeqCst) + 1))
}

/// An effect failing with its run number until run `successful`, which succeeds with it.
fn failing_until(successful: usize) -> (Arc<AtomicUsize>, Effect<usize, usize>) {
    let (runs, count) = counter();
    (runs, count.try_map(move |run| if run >= successful { Ok(run) } else { Err(run) }))
}

#[tokio::test]
async fn retry_runs_again_until_the_effect_succeeds() {
    let (runs, flaky) = failing_until(3);
    assert_eq!(flaky.retry(Schedule::recurs(5)).run().await.ok(), Some(3));
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn retry_fails_with_the_last_error_once_the_schedule_stops() {
    let (runs, failing) = failing_until(usize::MAX);
    assert!(matches!(failing.retry(Schedule::recurs(2)).run().await, Err(RunError::Fail(3))));
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn retry_n_retries_at_most_that_many_times() {
    let (runs, failing) = failing_until(usize::MAX);
    assert!(matches!(failing.clone().retry_n(2).run().await, Err(RunError::Fail(3))));
    assert!(matches!(failing.retry_n(0).run().await, Err(RunError::Fail(4))));
    assert_eq!(runs.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn each_run_of_a_retried_effect_starts_the_schedule_afresh() {
    let (runs, failing) = failing_until(usize::MAX);
    let retried = failing.retry(Schedule::recurs(1));
    assert!(matches!(retried.clone().run().await, Err(RunError::Fail(2))));
    assert!(matches!(retried.run().await, Err(RunError::Fail(4))));
    assert_eq!(runs.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn retry_waits_the_schedule_delays_on_the_context_clock() {
    let clock = ManualClock::starting_at(start());
    let (runs, failing) = failing_until(usize::MAX);
    let backoff = Schedule::exponential(secs(1), 2.0).up_to(Some(3), None);
    let retried = failing.retry(backoff).provide_context(clock.context());

    assert!(matches!(retried.run().await, Err(RunError::Fail(4))));
    assert_eq!(clock.sleeps(), vec![secs(1), secs(2), secs(4)]);
    assert_eq!(runs.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn interrupting_a_retry_while_it_waits_stops_it() {
    let clock = StuckClock::new();
    let (runs, failing) = failing_until(usize::MAX);
    let fiber =
        failing.retry(Schedule::spaced(secs(1))).provide_context(clock.context()).run_fork();
    clock.asleep().await;

    fiber.interrupt_handle().interrupt_now();
    assert!(matches!(fiber.join::<NoRequirements>().run().await, Err(RunError::Interrupted)));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn retry_feeds_each_error_to_the_schedule() {
    let (runs, failing) = failing_until(usize::MAX);
    let while_odd = Schedule::recurs(10).while_input(|meta| meta.input % 2 == 1);
    assert!(matches!(failing.retry(while_odd).run().await, Err(RunError::Fail(2))));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn retry_leaves_failures_with_defects_alone() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let dying: Effect<(), &str> = Effect::suspend(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        Effect::fail_cause(Cause::fail("lost").combine(Cause::die(Defect::new("bug"))))
    });
    assert!(matches!(dying.retry(Schedule::recurs(3)).run().await, Err(RunError::Defect(_))));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn retry_recovers_failures_accompanied_by_interruption() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let interrupted_once: Effect<&str, &str> = Effect::suspend(move || {
        if counted.fetch_add(1, Ordering::SeqCst) == 0 {
            Effect::fail_cause(Cause::fail("lost").combine(Cause::interrupt(None)))
        } else {
            Effect::succeed("done")
        }
    });
    assert_eq!(interrupted_once.retry(Schedule::recurs(1)).run().await.ok(), Some("done"));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repeat_runs_until_the_schedule_stops_and_ends_with_its_output() {
    let (runs, count) = counter();
    assert_eq!(count.repeat(Schedule::recurs(2)).run().await.ok(), Some(2));
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn repeat_n_repeats_that_many_times_and_ends_with_the_last_value() {
    let (runs, count) = counter();
    assert_eq!(count.clone().repeat_n(2).run().await.ok(), Some(3));
    assert_eq!(count.repeat_n(0).run().await.ok(), Some(4));
    assert_eq!(runs.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn repeat_stops_at_the_first_failure() {
    let (runs, count) = counter();
    let failing_second = count.try_map(|run| if run == 2 { Err(run) } else { Ok(run) });
    assert!(matches!(
        failing_second.repeat(Schedule::forever()).run().await,
        Err(RunError::Fail(2))
    ));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn repeat_feeds_each_value_to_the_schedule() {
    let (_, count) = counter();
    let below_three = Schedule::identity().while_input(|meta| meta.input < 3);
    assert_eq!(count.clone().repeat(below_three).run().await.ok(), Some(3));

    let collected = Schedule::identity().collect_outputs().up_to(Some(2), None);
    assert_eq!(count.repeat(collected).run().await.ok(), Some(vec![4, 5, 6]));
}

#[tokio::test]
async fn repeat_waits_the_schedule_delays_on_the_context_clock() {
    let clock = ManualClock::starting_at(start());
    let (runs, count) = counter();
    let spaced = Schedule::spaced(secs(1)).up_to(Some(2), None);
    let repeated = count.repeat(spaced).provide_context(clock.context());

    assert_eq!(repeated.run().await.ok(), Some(2));
    assert_eq!(clock.sleeps(), vec![secs(1), secs(1)]);
    assert_eq!(runs.load(Ordering::SeqCst), 3);
}

/// The clock times, from the start, at which an effect taking `work` began, repeated by
/// `schedule`.
async fn run_starts(work: Duration, schedule: Schedule<usize, (), Infallible>) -> Vec<Duration> {
    let clock = ManualClock::starting_at(start());
    let starts = Arc::new(Mutex::new(Vec::new()));
    let (log, worker) = (Arc::clone(&starts), Arc::clone(&clock));
    let job: Effect<(), Infallible> = Effect::sync(move || {
        log.lock().unwrap_or_else(PoisonError::into_inner).push(worker.elapsed());
        worker.work(work);
    });
    let finished = job.repeat(schedule).provide_context(clock.context()).run().await;
    assert!(finished.is_ok());
    starts.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

#[tokio::test]
async fn fixed_counts_run_time_against_the_interval_where_spaced_does_not() {
    let fixed = run_starts(secs(3), Schedule::fixed(secs(10)).up_to(Some(3), None)).await;
    let spaced = run_starts(secs(3), Schedule::spaced(secs(10)).up_to(Some(3), None)).await;
    assert_eq!(fixed, [0, 13, 23, 33].map(secs));
    assert_eq!(spaced, [0, 13, 26, 39].map(secs));
}

#[tokio::test]
async fn fixed_runs_late_work_at_once_instead_of_catching_up() {
    let late = run_starts(secs(15), Schedule::fixed(secs(10)).up_to(Some(3), None)).await;
    assert_eq!(late, [0, 25, 40, 55].map(secs));
}

#[tokio::test]
async fn a_failing_schedule_effect_fails_the_repetition() {
    let (runs, count) = counter();
    let breaking = Schedule::recurs(3).map_effect(|meta| {
        if meta.attempt == 2 { Effect::fail(usize::MAX) } else { Effect::succeed(meta.output) }
    });
    assert!(matches!(count.repeat(breaking).run().await, Err(RunError::Fail(usize::MAX))));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}
