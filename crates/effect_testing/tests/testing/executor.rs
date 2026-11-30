use std::convert::Infallible;

use effect_std::Effect;
use effect_testing::{TestExecutor, run_effect_test, run_effect_test_exit};

use crate::support::{Log, entries, record};

/// An effect that yields to other fibers `times` times, then records `"done"`.
fn busy(log: &Log, times: usize) -> Effect<(), Infallible> {
    (0..times)
        .fold(Effect::unit(), |steps, _| steps.zip_right(Effect::yield_now()))
        .zip_right(record(log, "done"))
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
