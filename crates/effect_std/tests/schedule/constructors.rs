use std::time::Duration;

use effect_std::{Done, Effect, Schedule, ScheduleStep};

use crate::support::{decisions, millis, secs, units};

const ZERO: Duration = Duration::ZERO;

#[test]
fn forever_recurs_without_delay_counting_recurrences() {
    let forever: Schedule<usize> = Schedule::forever();
    assert_eq!(decisions(&forever, units(3)), vec![Ok((0, ZERO)), Ok((1, ZERO)), Ok((2, ZERO))]);
}

#[test]
fn recurs_stops_with_its_count_after_that_many_recurrences() {
    let twice: Schedule<usize> = Schedule::recurs(2);
    assert_eq!(decisions(&twice, units(3)), vec![Ok((0, ZERO)), Ok((1, ZERO)), Err(Done(2))]);

    let never: Schedule<usize> = Schedule::recurs(0);
    assert_eq!(decisions(&never, units(1)), vec![Err(Done(0))]);
}

#[test]
fn once_recurs_a_single_time() {
    let once: Schedule<()> = Schedule::once();
    assert_eq!(decisions(&once, units(2)), vec![Ok(((), ZERO)), Err(Done(()))]);
}

#[test]
fn spaced_waits_the_same_delay_each_time() {
    let spaced: Schedule<usize> = Schedule::spaced(secs(5));
    assert_eq!(
        decisions(&spaced, units(3)),
        vec![Ok((0, secs(5))), Ok((1, secs(5))), Ok((2, secs(5)))]
    );
}

#[test]
fn exponential_multiplies_each_delay_by_its_factor() {
    let doubling: Schedule<Duration> = Schedule::exponential(millis(100), 2.0);
    let delays: Vec<_> = [100, 200, 400, 800].map(|ms| Ok((millis(ms), millis(ms)))).into();
    assert_eq!(decisions(&doubling, units(4)), delays);

    let half_again: Schedule<Duration> = Schedule::exponential(secs(1), 1.5);
    let delays: Vec<_> = [1000, 1500, 2250].map(|ms| Ok((millis(ms), millis(ms)))).into();
    assert_eq!(decisions(&half_again, units(3)), delays);
}

#[test]
fn exponential_saturates_instead_of_overflowing() {
    let huge: Schedule<Duration> = Schedule::exponential(secs(1), 1e300);
    let last = decisions(&huge, units(3)).pop();
    assert_eq!(last, Some(Ok((Duration::MAX, Duration::MAX))));

    let negative: Schedule<Duration> = Schedule::exponential(secs(1), -2.0);
    assert_eq!(decisions(&negative, units(2)).pop(), Some(Ok((ZERO, ZERO))));
}

#[test]
fn fibonacci_follows_the_fibonacci_sequence() {
    let fibonacci: Schedule<Duration> = Schedule::fibonacci(secs(1));
    let delays: Vec<_> = [1, 1, 2, 3, 5, 8].map(|s| Ok((secs(s), secs(s)))).into();
    assert_eq!(decisions(&fibonacci, units(6)), delays);
}

#[test]
fn linear_grows_by_its_base_each_time() {
    let linear: Schedule<Duration> = Schedule::linear(secs(2));
    let delays: Vec<_> = [2, 4, 6].map(|s| Ok((secs(s), secs(s)))).into();
    assert_eq!(decisions(&linear, units(3)), delays);
}

#[test]
fn from_delay_recurs_once_after_its_delay() {
    let delay: Schedule<Duration> = Schedule::from_delay(secs(3));
    assert_eq!(decisions(&delay, units(2)), vec![Ok((secs(3), secs(3))), Err(Done(ZERO))]);
}

#[test]
fn during_recurs_until_its_duration_has_elapsed() {
    let during: Schedule<Duration> = Schedule::during(secs(10));
    let steps = [0, 4, 10, 11].map(|s| (secs(s), ())).into();
    assert_eq!(
        decisions(&during, steps),
        vec![Ok((ZERO, ZERO)), Ok((secs(4), ZERO)), Ok((secs(10), ZERO)), Err(Done(secs(11)))]
    );
}

#[test]
fn windowed_waits_for_the_end_of_the_current_window() {
    let windowed: Schedule<usize> = Schedule::windowed(secs(10));
    let steps = [0, 3, 17, 30].map(|s| (secs(s), ())).into();
    assert_eq!(
        decisions(&windowed, steps),
        vec![Ok((0, secs(10))), Ok((1, secs(7))), Ok((2, secs(3))), Ok((3, secs(10)))]
    );
}

#[test]
fn fixed_keeps_to_intervals_from_the_first_step() {
    let fixed: Schedule<usize> = Schedule::fixed(secs(10));
    let steps = [3, 16, 26].map(|s| (secs(s), ())).into();
    assert_eq!(
        decisions(&fixed, steps),
        vec![Ok((0, secs(10))), Ok((1, secs(7))), Ok((2, secs(7)))]
    );
}

#[test]
fn fixed_recurs_at_once_when_running_behind() {
    let fixed: Schedule<usize> = Schedule::fixed(secs(10));
    let steps = [15, 40, 55].map(|s| (secs(s), ())).into();
    assert_eq!(decisions(&fixed, steps), vec![Ok((0, secs(10))), Ok((1, ZERO)), Ok((2, ZERO))]);

    let unbounded: Schedule<usize> = Schedule::fixed(ZERO);
    assert_eq!(decisions(&unbounded, units(2)), vec![Ok((0, ZERO)), Ok((1, ZERO))]);
}

#[test]
fn identity_outputs_each_input() {
    let identity: Schedule<&str, &str> = Schedule::identity();
    let steps = vec![(ZERO, "a"), (ZERO, "b")];
    assert_eq!(decisions(&identity, steps), vec![Ok(("a", ZERO)), Ok(("b", ZERO))]);
}

#[test]
fn unfold_outputs_successive_states() {
    let tripling: Schedule<u64> = Schedule::unfold(1, |n| n * 3);
    assert_eq!(decisions(&tripling, units(3)), vec![Ok((1, ZERO)), Ok((3, ZERO)), Ok((9, ZERO))]);
}

#[test]
fn every_run_of_a_schedule_starts_fresh() {
    let once: Schedule<()> = Schedule::once();
    let fibonacci: Schedule<Duration> = Schedule::fibonacci(secs(1));
    for _ in 0..2 {
        assert_eq!(decisions(&once, units(2)), vec![Ok(((), ZERO)), Err(Done(()))]);
        assert_eq!(decisions(&fibonacci, units(1)), vec![Ok((secs(1), secs(1)))]);
    }
}

#[test]
fn from_step_builds_a_schedule_from_a_step_function() {
    let countdown: Schedule<u64, u64> = Schedule::from_step(Effect::sync(|| {
        ScheduleStep::new(|_now, input: &u64| {
            let input = *input;
            Effect::sync(move || if input > 0 { Ok((input, secs(input))) } else { Err(Done(0)) })
        })
    }));
    let steps = vec![(ZERO, 2), (ZERO, 1), (ZERO, 0)];
    assert_eq!(
        decisions(&countdown, steps),
        vec![Ok((2, secs(2))), Ok((1, secs(1))), Err(Done(0))]
    );
}
