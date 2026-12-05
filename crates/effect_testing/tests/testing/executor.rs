use std::convert::Infallible;

use effect_std::{Concurrency, Effect, Effectful, Fiber, Latch};
use effect_testing::{TestExecutor, run_effect_test, run_effect_test_exit};

use crate::support::{Log, entries, record};

/// An effect that yields to other fibers `times` times, then records `"done"`.
fn busy(log: &Log, times: usize) -> Effect<(), Infallible> {
    (0..times)
        .fold(Effect::unit(), |steps, _| steps.zip_right(Effect::yield_now()))
        .zip_right(record(log, "done"))
}

/// Forks every effect in order, then joins each.
fn fork_all_and_join(effects: Vec<Effect<(), Infallible>>) -> Effect<(), Infallible> {
    let forks = effects.into_iter().map(|effect| effect.fork_child::<Infallible>());
    Effect::all(forks, Concurrency::Sequential).flat_map(|fibers: Vec<Fiber<(), Infallible>>| {
        Effect::all(fibers.into_iter().map(|fiber| fiber.join()), Concurrency::Sequential).discard()
    })
}

/// A fiber that waits at a latch, one that opens it and yields, and one already ready: the
/// woken waiter runs after the fiber that was ready before it.
fn wake_order(log: &Log) -> Effect<(), Infallible> {
    let latch = Latch::new(false);
    let waiter = latch.wait().zip_right(record(log, "waiter resumes"));
    let opener = record(log, "opener opens")
        .zip_right(latch.open().discard())
        .zip_right(Effect::yield_now())
        .zip_right(record(log, "opener resumes"));
    let bystander = record(log, "bystander runs");
    fork_all_and_join(vec![waiter, opener, bystander])
}

const FIFO_ORDER: [&str; 4] =
    ["opener opens", "bystander runs", "waiter resumes", "opener resumes"];

#[test]
fn fibers_take_their_turns_in_the_order_they_become_ready() {
    let log = Log::default();
    run_effect_test(wake_order(&log));
    assert_eq!(entries(&log), FIFO_ORDER);
}

// A multi-threaded Tokio runtime runs a task woken by the running task next, ahead of tasks
// already queued; the test executor's fibers keep their FIFO turns on any runtime.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_executor_layer_keeps_fifo_turns_on_a_multi_threaded_runtime() {
    let log = Log::default();
    let program = wake_order(&log).provide(TestExecutor::layer());

    assert!(program.run_exit().await.into_result().is_ok());
    assert_eq!(entries(&log), FIFO_ORDER);
}

#[test]
fn draining_waits_until_every_forked_fiber_parks_or_finishes() {
    let log = Log::default();
    let program = busy(&log, 1_000)
        .fork_child::<Infallible>()
        .zip_right(busy(&log, 10).fork_child())
        .zip_right(TestExecutor::drain());

    run_effect_test(program);
    assert_eq!(entries(&log), vec!["done", "done"]);
}

fn spin() -> Effect<(), Infallible> {
    Effect::yield_now().flat_map(|()| spin())
}

#[test]
fn draining_dies_when_a_fiber_never_parks() {
    let program = spin().fork_child::<Infallible>().zip_right(TestExecutor::drain());

    let cause = run_effect_test_exit(program).into_result().expect_err("the drain gives up");
    assert!(cause.has_defect());
}

#[test]
fn run_effect_test_returns_the_value() {
    assert_eq!(run_effect_test(Effect::<u32, Infallible>::succeed(7)), 7);
}

#[test]
fn run_effect_test_exit_reports_failures() {
    let exit = run_effect_test_exit(Effect::<u32, &str>::fail("broken"));
    assert_eq!(exit.into_result().ok(), None);
}

#[test]
#[should_panic(expected = "broken")]
fn run_effect_test_panics_with_the_failure() {
    run_effect_test(Effect::<u32, &str>::fail("broken"));
}
