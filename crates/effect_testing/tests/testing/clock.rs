use std::convert::Infallible;
use std::time::{Duration, SystemTime};

use effect_std::{Effect, Effectful, references};
use effect_testing::{TestClock, run_effect_test};

use crate::support::{Log, entries, record};

fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The virtual time elapsed since the test clock's default start, the Unix epoch.
fn elapsed<E: Send + Sync + 'static>() -> Effect<Duration, E> {
    Effect::reference::<references::Clock>()
        .map(|clock| clock.now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default())
}

fn sleep_then_record(log: &Log, delay: u64) -> Effect<(), Infallible> {
    Effect::sleep(seconds(delay)).zip_right(record(log, format!("woke after {delay}s")))
}

#[test]
fn sleepers_wake_in_virtual_time_order() {
    let log = Log::default();
    let program = sleep_then_record(&log, 3)
        .fork_child::<Infallible>()
        .zip_right(sleep_then_record(&log, 1).fork_child())
        .zip_right(sleep_then_record(&log, 2).fork_child())
        .zip_right(TestClock::advance(seconds(3)))
        .zip_right(elapsed());

    assert_eq!(run_effect_test(program), seconds(3));
    assert_eq!(entries(&log), vec!["woke after 1s", "woke after 2s", "woke after 3s"]);
}

#[test]
fn chained_sleeps_fire_at_each_virtual_tick() {
    let log = Log::default();
    let tick = {
        let log = log.clone();
        Effect::<(), Infallible>::sleep(seconds(1))
            .zip_right(elapsed())
            .flat_map(move |at| record(&log, format!("tick at {}s", at.as_secs())))
    };
    let ticking = tick.clone().zip_right(tick.clone()).zip_right(tick);
    let program = ticking.fork_child::<Infallible>().zip_right(TestClock::advance(seconds(3)));

    run_effect_test(program);
    assert_eq!(entries(&log), vec!["tick at 1s", "tick at 2s", "tick at 3s"]);
}

#[test]
fn a_sleeper_stays_asleep_until_its_deadline() {
    let program =
        Effect::<(), Infallible>::sleep(seconds(5)).fork_child::<Infallible>().flat_map(|fiber| {
            let handle = fiber.interrupt_handle();
            let early = TestClock::advance(seconds(4)).zip_right(Effect::sync({
                let handle = handle.clone();
                move || handle.is_done()
            }));
            let due =
                TestClock::advance(seconds(1)).zip_right(Effect::sync(move || handle.is_done()));
            early.zip(due)
        });

    assert_eq!(run_effect_test(program), (false, true));
}

#[test]
fn set_time_jumps_the_clock_and_wakes_due_sleepers() {
    let log = Log::default();
    let target = SystemTime::UNIX_EPOCH + seconds(60);
    let program = sleep_then_record(&log, 30)
        .fork_child::<Infallible>()
        .zip_right(sleep_then_record(&log, 90).fork_child())
        .zip_right(TestClock::set_time(target))
        .zip_right(elapsed());

    assert_eq!(run_effect_test(program), seconds(60));
    assert_eq!(entries(&log), vec!["woke after 30s"]);
}

#[test]
fn a_test_clock_layer_starts_at_its_initial_time() {
    let start = SystemTime::UNIX_EPOCH + seconds(1_000);
    let program = Effect::<(), Infallible>::sleep(seconds(5))
        .fork_child::<Infallible>()
        .zip_right(TestClock::advance(seconds(5)))
        .zip_right(Effect::reference::<references::Clock>().map(|clock| clock.now()))
        .provide(TestClock::layer(start));

    assert_eq!(run_effect_test(program), start + seconds(5));
}

#[test]
fn a_cancelled_sleep_leaves_the_clock() {
    use effect_rt::Clock;

    let clock = TestClock::new(SystemTime::UNIX_EPOCH);
    let sleeping = clock.sleep(seconds(5));
    assert_eq!(clock.pending_sleepers(), 1);

    drop(sleeping);
    assert_eq!(clock.pending_sleepers(), 0);
}

#[test]
fn set_time_can_move_the_clock_backwards() {
    let program = TestClock::set_time(SystemTime::UNIX_EPOCH + seconds(10))
        .zip_right(TestClock::set_time(SystemTime::UNIX_EPOCH + seconds(5)))
        .zip_right(elapsed::<Infallible>());

    assert_eq!(run_effect_test(program), seconds(5));
}
