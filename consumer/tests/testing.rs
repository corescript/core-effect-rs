//! The test runtime through the facade's optional `testing` feature, as a downstream crate's tests
//! use it.
#![cfg(feature = "testing")]

use std::time::Duration;

use core_effect::prelude::*;
use core_effect::testing::{TestClock, TestLogger, run_effect_test};

#[test]
fn virtual_time_and_captured_logs_through_the_facade() {
    let nap: Effect<&str> = Effect::sleep(Duration::from_secs(3600))
        .zip_right(Effect::log_info("woke"))
        .as_value("rested");
    let program = nap
        .fork_child::<std::convert::Infallible>()
        .flat_map(|fiber| TestClock::advance(Duration::from_secs(3600)).zip_right(fiber.join()))
        .zip(TestLogger::entries());

    let (rested, entries) = run_effect_test(program);
    assert_eq!(rested, "rested");
    assert_eq!(
        entries.iter().map(|entry| entry.message().to_owned()).collect::<Vec<_>>(),
        ["woke"]
    );
}

#[core_effect::testing::effect_test]
fn an_effect_test_through_the_facade() -> Effect<(), std::convert::Infallible> {
    effect! {
        let nap = Effect::<(), std::convert::Infallible>::sleep(Duration::from_secs(60));
        let fiber = yield_!(nap.as_value(3).fork_child());
        yield_!(TestClock::advance(Duration::from_secs(60)));
        assert_eq!(yield_!(fiber.join()), 3);
        Ok(())
    }
}
