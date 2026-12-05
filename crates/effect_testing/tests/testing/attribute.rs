use std::convert::Infallible;
use std::time::Duration;

use effect_std::prelude::*;
use effect_testing::{TestClock, effect_test};

#[effect_test]
fn an_effect_test_runs_its_effect_on_the_test_runtime() -> Effect<(), Infallible> {
    effect! {
        let nap = Effect::<(), Infallible>::sleep(Duration::from_secs(60)).as_value(7);
        let fiber = yield_!(nap.fork_child());
        yield_!(TestClock::advance(Duration::from_secs(60)));
        assert_eq!(yield_!(fiber.join()), 7);
        Ok(())
    }
}

#[effect_test]
#[should_panic(expected = "broken")]
fn an_effect_test_fails_with_the_failure_of_its_effect() -> Effect<(), &'static str> {
    Effect::fail("broken")
}

#[derive(Debug, Clone)]
struct TransientError;

/// The proposal's example: a retried effect backs off exponentially on virtual time.
#[effect_test]
fn retries_with_exponential_backoff() -> Effect<(), TransientError> {
    effect! {
        let attempts = yield_!(Ref::make(0_usize));
        let fiber = yield_!(
            effect! {
                let n = yield_!(attempts.update_and_get(|n| n + 1));
                if n < 3 {
                    return Err(TransientError);
                }
                Ok("ok")
            }
            .retry(Schedule::exponential(Duration::from_secs(1), 2.0))
            .fork_child()
        );
        yield_!(TestClock::advance(Duration::from_secs(1)));
        assert_eq!(yield_!(attempts.get()), 2);
        yield_!(TestClock::advance(Duration::from_secs(2)));
        let value = yield_!(fiber.join());
        assert_eq!(value, "ok");
        Ok(())
    }
}
