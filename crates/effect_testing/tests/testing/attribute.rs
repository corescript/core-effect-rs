use std::convert::Infallible;
use std::time::Duration;

use effect_std::prelude::*;
use effect_testing::{TestClock, effect_test};

#[effect_test]
fn an_effect_test_runs_its_effect_on_the_test_runtime() -> Effect<(), Infallible> {
    effect! {
        let nap = Effect::<(), Infallible>::sleep(Duration::from_secs(60)).as_value(7);
        let fiber = yield_!(nap.fork_child());
        yield_!(TestClock::adjust(Duration::from_secs(60)));
        assert_eq!(yield_!(fiber.join()), 7);
        Ok(())
    }
}

#[effect_test]
#[should_panic(expected = "broken")]
fn an_effect_test_fails_with_the_failure_of_its_effect() -> Effect<(), &'static str> {
    Effect::fail("broken")
}
