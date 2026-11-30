## 0.1.0 (2026-11-30)

### Features

#### Add the deterministic test runtime

`run_effect_test` and `#[effect_test]` run effects on a single-threaded runtime whose `TestExecutor` knows when every fiber has parked, with a `TestClock` whose time moves only when the test moves it, a seeded `TestRandom` that tests can feed, and a `TestLogger` that captures every entry.
