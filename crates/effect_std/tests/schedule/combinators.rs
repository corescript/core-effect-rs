use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_std::{Done, Effect, Schedule};

use crate::support::{Float, Seeded, decisions, decisions_in, millis, secs, units, with_random};

const ZERO: Duration = Duration::ZERO;

#[test]
fn map_transforms_each_output_with_its_metadata() {
    let schedule: Schedule<(usize, usize, Duration), ()> =
        Schedule::spaced(secs(1)).map(|meta| (meta.attempt, meta.output, meta.duration));
    assert_eq!(
        decisions(&schedule, units(2)),
        vec![Ok(((1, 0, secs(1)), secs(1))), Ok(((2, 1, secs(1)), secs(1)))]
    );
}

#[test]
fn map_sees_the_input_and_elapsed_time() {
    let schedule: Schedule<(&str, Duration), &str> =
        Schedule::forever().map(|meta| (meta.input, meta.elapsed));
    let steps = vec![(secs(2), "first"), (secs(7), "second")];
    assert_eq!(
        decisions(&schedule, steps),
        vec![Ok((("first", ZERO), ZERO)), Ok((("second", secs(5)), ZERO))]
    );
}

#[test]
fn map_transforms_the_final_output_too() {
    let mapped: Schedule<usize> = Schedule::recurs(1).map(|meta| meta.output + 100);
    assert_eq!(decisions(&mapped, units(2)), vec![Ok((100, ZERO)), Err(Done(101))]);

    let effectful: Schedule<usize> =
        Schedule::recurs(1).map_effect(|meta| Effect::succeed(meta.output * 10 + 1));
    assert_eq!(decisions(&effectful, units(2)), vec![Ok((1, ZERO)), Err(Done(11))]);
}

#[test]
fn tap_runs_its_effect_only_when_recurring() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let tapped: Schedule<usize> = Schedule::recurs(2).tap(move |meta| {
        let (log, attempt) = (Arc::clone(&log), meta.attempt);
        Effect::sync(move || log.lock().unwrap_or_else(PoisonError::into_inner).push(attempt))
    });
    assert_eq!(decisions(&tapped, units(3)), vec![Ok((0, ZERO)), Ok((1, ZERO)), Err(Done(2))]);
    assert_eq!(*seen.lock().unwrap_or_else(PoisonError::into_inner), vec![1, 2]);
}

#[test]
fn while_input_stops_at_the_first_rejected_step() {
    let below_two: Schedule<usize> = Schedule::forever().while_input(|meta| meta.output < 2);
    assert_eq!(decisions(&below_two, units(3)), vec![Ok((0, ZERO)), Ok((1, ZERO)), Err(Done(2))]);

    let until_stop: Schedule<&str, &str> =
        Schedule::identity().while_input(|meta| meta.input != "stop");
    let steps = vec![(ZERO, "go"), (ZERO, "stop")];
    assert_eq!(decisions(&until_stop, steps), vec![Ok(("go", ZERO)), Err(Done("stop"))]);
}

#[test]
fn delays_can_be_replaced_or_extended() {
    let tripled: Schedule<usize> =
        Schedule::spaced(secs(1)).modify_delay(|meta| Effect::succeed(meta.duration * 3));
    assert_eq!(decisions(&tripled, units(1)), vec![Ok((0, secs(3)))]);

    let extended: Schedule<usize> =
        Schedule::spaced(secs(1)).add_delay(|_| Effect::succeed(millis(500)));
    assert_eq!(decisions(&extended, units(1)), vec![Ok((0, millis(1500)))]);

    let stopped: Schedule<usize> = Schedule::recurs(0).add_delay(|_| Effect::succeed(secs(9)));
    assert_eq!(decisions(&stopped, units(1)), vec![Err(Done(0))]);
}

#[test]
fn jittered_scales_by_the_context_random_float() {
    let jittered: Schedule<usize> = Schedule::spaced(secs(10)).jittered();
    let at = |draw: f64| decisions_in(&jittered, units(1), &with_random(Arc::new(Float(draw))));

    assert_eq!(at(0.0), vec![Ok((0, secs(8)))]);
    assert_eq!(at(0.5), vec![Ok((0, secs(10)))]);
    let Some(Ok((_, highest))) = at(1.0 - f64::EPSILON).pop() else { panic!("expected a delay") };
    assert!(highest > millis(11_999) && highest <= secs(12), "{highest:?}");
}

#[test]
fn jittered_delays_stay_within_a_fifth_of_the_original_for_any_seed() {
    let bases = [Duration::from_nanos(1), millis(7), secs(1), Duration::from_nanos(123_456_789)];
    for base in bases {
        let jittered: Schedule<usize> = Schedule::spaced(base).jittered();
        for seed in 0..300 {
            for decision in decisions_in(&jittered, units(4), &with_random(Seeded::new(seed))) {
                let Ok((_, delay)) = decision else { panic!("a spaced schedule always recurs") };
                let (low, high) = (base * 4 / 5, base * 6 / 5 + Duration::from_nanos(1));
                assert!(low <= delay && delay <= high, "{delay:?} for {base:?}, seed {seed}");
            }
        }
    }
}

#[test]
fn up_to_limits_recurrences_and_elapsed_time() {
    let twice: Schedule<usize> = Schedule::spaced(secs(1)).up_to(Some(2), None);
    assert_eq!(decisions(&twice, units(3)), vec![Ok((0, secs(1))), Ok((1, secs(1))), Err(Done(2))]);

    let two_seconds: Schedule<usize> = Schedule::spaced(secs(1)).up_to(None, Some(secs(2)));
    let steps = [0, 1, 2, 3].map(|s| (secs(s), ())).into();
    assert_eq!(
        decisions(&two_seconds, steps),
        vec![Ok((0, secs(1))), Ok((1, secs(1))), Ok((2, secs(1))), Err(Done(3))]
    );
}

#[test]
fn max_recurs_while_both_recur_with_the_longer_delay() {
    let longer: Schedule<Duration> = Schedule::spaced(secs(1)).max(Schedule::spaced(secs(3)));
    assert_eq!(decisions(&longer, units(2)), vec![Ok((secs(3), secs(3))), Ok((secs(3), secs(3)))]);

    let first_stops: Schedule<Duration> =
        Schedule::spaced(secs(5)).up_to(Some(1), None).max(Schedule::spaced(secs(2)));
    assert_eq!(decisions(&first_stops, units(2)), vec![Ok((secs(5), secs(5))), Err(Done(ZERO))]);
}

#[test]
fn min_recurs_while_either_recurs_with_the_shorter_delay() {
    let either: Schedule<Duration> = Schedule::spaced(secs(5))
        .up_to(Some(1), None)
        .min(Schedule::spaced(secs(2)).up_to(Some(3), None));
    let two = Ok((secs(2), secs(2)));
    assert_eq!(decisions(&either, units(4)), vec![two, two, two, Err(Done(ZERO))]);
}

#[test]
fn concat_result_runs_the_second_schedule_after_the_first_stops() {
    let sequenced: Schedule<Result<usize, usize>> = Schedule::spaced(secs(1))
        .up_to(Some(2), None)
        .concat_result(Schedule::spaced(secs(5)).up_to(Some(1), None));
    assert_eq!(
        decisions(&sequenced, units(4)),
        vec![Ok((Err(0), secs(1))), Ok((Err(1), secs(1))), Ok((Ok(0), secs(5))), Err(Done(Ok(1))),]
    );

    let merged: Schedule<usize> =
        Schedule::recurs(1).concat(Schedule::spaced(secs(5)).up_to(Some(1), None));
    assert_eq!(decisions(&merged, units(3)), vec![Ok((0, ZERO)), Ok((0, secs(5))), Err(Done(1))]);
}

#[test]
fn collect_outputs_accumulates_every_output() {
    let collected: Schedule<Vec<usize>> = Schedule::recurs(2).collect_outputs();
    assert_eq!(
        decisions(&collected, units(3)),
        vec![Ok((vec![0], ZERO)), Ok((vec![0, 1], ZERO)), Err(Done(vec![0, 1, 2]))]
    );
}
