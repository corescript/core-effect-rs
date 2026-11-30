use std::fmt::Debug;
use std::sync::Arc;
use std::time::SystemTime;

use effect_std::{Context, Effect, Exit, LogLevel, NoRequirements, references};

use crate::clock::TestClock;
use crate::executor::{CurrentTestExecutor, TestExecutor};
use crate::logger::{CurrentTestLogger, TestLogger};
use crate::random::TestRandom;

/// Runs `effect` on a new test runtime and returns its value.
///
/// The runtime is a single-threaded Tokio runtime whose fibers run on a [`TestExecutor`], with a
/// [`TestClock`] reading the Unix epoch, a [`TestRandom`] seeded with `0`, and a [`TestLogger`]
/// that captures entries at every level.
///
/// # Panics
///
/// Panics with the failure's report when `effect` fails, dies, or is interrupted, and when the
/// Tokio runtime cannot start.
#[expect(
    clippy::must_use_candidate,
    reason = "tests run effects of `()` for their assertions; `must_use` would flag each call"
)]
pub fn run_effect_test<A, E>(effect: Effect<A, E>) -> A
where
    A: Send + 'static,
    E: Debug + Send + Sync + 'static,
{
    match run_effect_test_exit(effect).into_result() {
        Ok(value) => value,
        Err(cause) => panic!("the effect test failed:\n{}", cause.pretty()),
    }
}

/// Runs `effect` on a new test runtime, as [`run_effect_test`] does, and returns its [`Exit`].
///
/// # Panics
///
/// Panics when the Tokio runtime cannot start.
#[must_use]
pub fn run_effect_test_exit<A, E>(effect: Effect<A, E>) -> Exit<A, E>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
    let runtime =
        runtime.unwrap_or_else(|error| panic!("the test runtime could not start: {error}"));
    runtime.block_on(effect.run_exit_with(test_context()))
}

fn test_context() -> Context<NoRequirements> {
    let (executor, logger) = (TestExecutor::new(), TestLogger::new());
    let clock = TestClock::new(SystemTime::UNIX_EPOCH).installed_in(&Context::empty());
    let context = TestRandom::new(0)
        .installed_in(&clock)
        .with_reference::<references::Scheduler>(Arc::new(executor.clone()))
        .with_reference::<CurrentTestExecutor>(Some(executor))
        .with_reference::<references::Logger>(Arc::new(logger.clone()))
        .with_reference::<CurrentTestLogger>(Some(logger));
    context.with_reference::<references::MinimumLogLevel>(LogLevel::All)
}
