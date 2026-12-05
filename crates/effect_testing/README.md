# effect_testing

Deterministic testing for [`effect_std`](https://docs.rs/effect_std), part of [`core-effect-rs`](https://github.com/corescript/core-effect-rs).

`run_effect_test` runs an effect on a single-threaded test runtime:

- `TestExecutor` runs its fibers one turn at a time, strictly in the order they become ready, and knows when every one has finished or parked;
- `TestClock` replaces the clock, so time moves only when the test calls `TestClock::advance` or `TestClock::set_time`, waking sleepers one deadline at a time;
- `TestRandom` replaces the random generator with a seeded sequence that tests can feed values into;
- `TestLogger` captures log entries at every level for assertions.

`TestExecutor::layer`, `TestClock::layer`, `TestRandom::layer`, and `TestLogger::layer` install each piece under any runtime.

```rust
use std::convert::Infallible;
use std::time::Duration;

use effect_std::{Effect, Effectful};
use effect_testing::{TestClock, run_effect_test};

let program = Effect::<(), Infallible>::sleep(Duration::from_secs(3600))
    .as_value("woke")
    .fork_child::<Infallible>()
    .flat_map(|fiber| TestClock::advance(Duration::from_secs(3600)).zip_right(fiber.join()));

// An hour of virtual time passes at once.
assert_eq!(run_effect_test(program), "woke");
```

Applications that depend on the `core_effect` facade reach this crate as `core_effect::testing` by enabling its `testing` feature in their dev-dependencies.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
