use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use effect_rt::{Concurrency, Effect, Exit, Value};
use tokio::sync::Barrier;

use crate::support::{
    Log, PATIENCE, entries, fail, failure, record, rendezvous, run, succeed, success,
};

fn values<T: std::any::Any>(exit: Exit) -> Vec<T> {
    success::<Vec<Value>>(exit).into_iter().filter_map(|value| value.take::<T>().ok()).collect()
}

fn delayed<T: Clone + Send + Sync + 'static>(millis: u64, value: T) -> Effect {
    Effect::sleep(Duration::from_millis(millis)).zip_right(succeed(value))
}

#[tokio::test]
async fn sequential_all_keeps_input_order() {
    let effects = vec![delayed(20, 1_u8), delayed(1, 2_u8), succeed(3_u8)];
    let exit = run(Effect::all(effects, Concurrency::Sequential)).await;

    assert_eq!(values::<u8>(exit), vec![1, 2, 3]);
}

#[tokio::test]
async fn concurrent_all_keeps_input_order_and_overlaps_work() {
    let barrier = Arc::new(Barrier::new(3));
    let effects = [1_u8, 2, 3].map(|value| rendezvous(&barrier).zip_right(succeed(value))).to_vec();
    let exit =
        tokio::time::timeout(PATIENCE, run(Effect::all(effects, Concurrency::Unbounded))).await;

    assert_eq!(values::<u8>(exit.expect("the effects never met")), vec![1, 2, 3]);
}

#[tokio::test]
async fn all_fails_fast_and_interrupts_the_remaining_effects() {
    let log = Log::default();
    let slow = Effect::never().ensuring(record(&log, "slow interrupted"));
    let failing = Effect::sleep(Duration::from_millis(10)).zip_right(fail("broken"));
    let cause = failure(run(Effect::all(vec![slow, failing], Concurrency::Unbounded)).await);

    assert!(cause.has_failure());
    assert!(!cause.has_interruption());
    assert_eq!(entries(&log), vec!["slow interrupted"]);
}

#[tokio::test]
async fn bounded_all_never_runs_more_than_its_limit_at_once() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let effects = (0..6).map(|_| {
        let (enter, leave) = (Arc::clone(&active), Arc::clone(&active));
        let peak = Arc::clone(&peak);
        Effect::from_fn(move || {
            let now = enter.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(now, Ordering::SeqCst);
            Exit::unit()
        })
        .zip_right(Effect::sleep(Duration::from_millis(10)))
        .zip_right(Effect::from_fn(move || {
            leave.fetch_sub(1, Ordering::SeqCst);
            Exit::unit()
        }))
    });

    assert!(run(Effect::all(effects, Concurrency::Bounded(2))).await.is_success());
    assert_eq!(peak.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn race_all_returns_the_first_success_and_interrupts_the_losers() {
    let log = Log::default();
    let loser = Effect::never().ensuring(record(&log, "loser interrupted"));
    let early_failure = fail("fast failure");
    let winner = delayed(20, "winner");

    let exit = run(Effect::race_all(vec![loser, early_failure, winner])).await;
    assert_eq!(success::<&str>(exit), "winner");
    assert_eq!(entries(&log), vec!["loser interrupted"]);
}

#[tokio::test]
async fn race_all_fails_with_every_cause_when_nothing_succeeds() {
    let cause = failure(run(Effect::race_all(vec![fail("a"), fail("b")])).await);
    assert_eq!(cause.reasons().len(), 2);
}

#[tokio::test]
async fn race_first_returns_the_first_completion_even_when_it_fails() {
    let cause = failure(run(Effect::race_first(vec![delayed(40, 1_u8), fail("first")])).await);
    assert!(cause.has_failure());
}
