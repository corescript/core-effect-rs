---
id: guide.testing-effects
title: Testing Effects
---

# Testing Effects

## What it does

Effects that sleep, retry on a schedule, draw random numbers, or log are hard to test against the real clock and the real generator: such tests are slow and flaky. The test runtime replaces all of these with deterministic versions. Time moves only when the test moves it, and an hour of virtual time passes at once; random numbers follow a seed; log entries are kept for assertions. Between steps of virtual time, the runtime lets every fiber run until it has nothing to do but wait, so what a test observes after moving the clock never depends on thread timing.

The precise contracts are in the rustdoc of [`effect_testing`](../crates/effect_testing/src/lib.rs): [`TestClock`](../crates/effect_testing/src/clock.rs), [`TestExecutor`](../crates/effect_testing/src/executor.rs), [`TestRandom`](../crates/effect_testing/src/random.rs), [`TestLogger`](../crates/effect_testing/src/logger.rs), and [`#[effect_test]`](../crates/effect_macros/src/lib.rs).

## How to use it

1. Enable the facade's `testing` feature for tests only:

   ```toml
   [dev-dependencies]
   core_effect = { version = "0.1", features = ["testing"] }
   ```

2. Write each test as a function returning the effect to check, marked `#[effect_test]` from `core_effect::testing`. The test passes when the effect succeeds and fails with the effect's failure report otherwise. Plain `#[test]` functions can call `run_effect_test(effect)`, which returns the effect's value.
3. Start the work under test on a fiber with `fork_child`, then move time with `TestClock::advance(duration)` or `TestClock::set_time(instant)`. Each sleeper due by then wakes in deadline order, and every fiber runs until it waits again before the next one wakes. The clock starts at the Unix epoch; ready fibers run in strict FIFO order.
4. Check what happened with `yield_!` and ordinary assertions: read a `Ref`, join the fiber, or read `TestLogger::entries()`, which holds every entry logged at any level.
5. Control randomness with `TestRandom::feed_u64s`, `feed_f64s`, and `feed_bools`, which queue the next draws; without them, draws follow a sequence seeded with `0`. `TestRandom::layer(seed)` and `TestClock::layer(start)` install a differently seeded generator or a clock starting elsewhere.

## Worked example

A retried effect backs off exponentially; the test observes each attempt at its virtual time:

```rust
use std::time::Duration;

use core_effect::prelude::*;
use core_effect::testing::{TestClock, effect_test};

#[derive(Debug, Clone)]
struct TransientError;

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
        assert_eq!(yield_!(fiber.join()), "ok");
        Ok(())
    }
}
```

The first attempt fails at once and the retry sleeps one virtual second; after `advance(1s)` the second attempt has run and failed, and the retry sleeps two more. After `advance(2s)` the third attempt succeeds. The test takes milliseconds.

## Limits and edge cases

- A test whose fibers keep running without ever waiting, such as an endless loop of `Effect::yield_now()`, never lets the runtime settle; moving the clock then dies with a report saying so.
- Fibers that wait on something outside the runtime, such as a real network call or a Tokio timer, count as waiting: moving the clock does not wait for them.
- Nothing moves time automatically. An effect that sleeps without a matching `advance` never wakes, so start such work on a fiber before moving the clock, as in the example.
- `TestClock::advance`, `TestRandom::feed_*`, `TestLogger::entries`, and `TestExecutor::drain` require their test references; otherwise they die with a defect naming the problem. Install standalone test services with their `layer` helpers. `TestRandom::feed_*_sync` feeds an explicit generator; `TestLogger::clear` clears the logger in the running fiber's context.
- Each `#[effect_test]` runs on its own single-threaded runtime with a fresh clock, generator, and logger, so tests never share state through them.
