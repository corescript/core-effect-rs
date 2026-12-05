use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use effect_std::{Concurrency, Effect, Effectful, NoRequirements, RunError, TimeoutError};
use tokio::sync::Barrier;

use crate::support::{Gate, Log, PATIENCE, entries, record};

type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

fn meet(barrier: &Arc<Barrier>) -> Plain<()> {
    let barrier = Arc::clone(barrier);
    Effect::from_future(move || {
        let barrier = Arc::clone(&barrier);
        async move {
            barrier.wait().await;
        }
    })
}

#[tokio::test]
async fn for_each_keeps_input_order_and_runs_concurrently() {
    let barrier = Arc::new(Barrier::new(3));
    let program: Plain<Vec<u8>> =
        Effect::for_each([1_u8, 2, 3], |n| meet(&barrier).as_value(n * 10), Concurrency::Unbounded);

    let finished = tokio::time::timeout(PATIENCE, program.run()).await;
    assert_eq!(finished.expect("the effects never met").ok(), Some(vec![10, 20, 30]));
}

#[tokio::test]
async fn all_fails_with_the_first_failure_and_interrupts_the_rest() {
    let log = Log::default();
    let slow: Plain<u8, &str> = Effect::never().ensuring(record(&log, "slow interrupted"));
    let failing: Plain<u8, &str> = Effect::fail("broken");

    let result = Effect::all([slow, failing], Concurrency::Unbounded).run().await;
    assert!(matches!(result, Err(RunError::Fail("broken"))));
    assert_eq!(entries(&log), vec!["slow interrupted"]);
}

#[tokio::test]
async fn race_succeeds_with_the_first_success() {
    let release = Gate::new();
    let slow: Plain<&str> = release.wait().as_value("slow");
    let fast: Plain<&str> = Effect::succeed("fast");

    assert_eq!(slow.race(fast).run().await.ok(), Some("fast"));
}

#[tokio::test]
async fn timeouts_interrupt_effects_that_take_too_long() {
    let stuck = || Plain::<u8, TimeoutError>::never();

    assert_eq!(stuck().timeout_opt(Duration::from_millis(5)).run().await.ok(), Some(None));
    assert!(matches!(
        stuck().timeout(Duration::from_millis(5)).run().await,
        Err(RunError::Fail(TimeoutError))
    ));
    let fallback = stuck().timeout_or_else(Duration::from_millis(5), || Effect::succeed(9));
    assert_eq!(fallback.run().await.ok(), Some(9));
}

#[tokio::test]
async fn timeouts_keep_results_that_arrive_in_time() {
    let quick: Plain<u8, TimeoutError> = Effect::succeed(1);
    assert_eq!(quick.timeout(PATIENCE).run().await.ok(), Some(1));
}
