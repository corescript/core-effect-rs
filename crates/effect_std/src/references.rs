//! The built-in [`Reference`]s the runtime and the standard effects read. A context that does
//! not set one uses its default.

use std::collections::BTreeMap;
use std::sync::Arc;

use effect_rt::{Concurrency, LiveClock, LiveRandom, MemoMap, TokioScheduler, references as keys};

use crate::context::Reference;
use crate::observability::{LogLevel, LogSpan, NoopTracer, StderrLogger};

/// The clock effects sleep on and read time from; default the system clock.
#[derive(Debug, Clone, Copy)]
pub struct Clock;

impl Reference for Clock {
    type Value = Arc<dyn effect_rt::Clock>;
    const ID: &'static str = keys::CLOCK;

    fn default_value() -> Self::Value {
        Arc::new(LiveClock)
    }
}

/// Where forked fibers run; default the Tokio runtime running the forking fiber.
#[derive(Debug, Clone, Copy)]
pub struct Scheduler;

impl Reference for Scheduler {
    type Value = Arc<dyn effect_rt::Scheduler>;
    const ID: &'static str = keys::SCHEDULER;

    fn default_value() -> Self::Value {
        Arc::new(TokioScheduler::current())
    }
}

/// How many steps a fiber runs before yielding to other tasks; default 2048.
#[derive(Debug, Clone, Copy)]
pub struct MaxOpsBeforeYield;

impl Reference for MaxOpsBeforeYield {
    type Value = usize;
    const ID: &'static str = keys::MAX_OPS_BEFORE_YIELD;

    fn default_value() -> usize {
        keys::DEFAULT_MAX_OPS_BEFORE_YIELD
    }
}

/// The concurrency [`Concurrency::Inherit`] means; default unbounded.
#[derive(Debug, Clone, Copy)]
pub struct CurrentConcurrency;

impl Reference for CurrentConcurrency {
    type Value = Concurrency;
    const ID: &'static str = keys::CURRENT_CONCURRENCY;

    fn default_value() -> Concurrency {
        Concurrency::Unbounded
    }
}

/// The context key of the memo map nested `Effectful::provide` calls share.
pub(crate) const CURRENT_MEMO_MAP: &str = "effect/CurrentMemoMap";

/// The memo map layers are shared through; a context without one gets a new map at each
/// `Effectful::provide`.
#[derive(Debug, Clone, Copy)]
pub struct CurrentMemoMap;

impl Reference for CurrentMemoMap {
    type Value = MemoMap;
    const ID: &'static str = CURRENT_MEMO_MAP;

    fn default_value() -> MemoMap {
        MemoMap::new()
    }
}

/// The [`Logger`](crate::Logger) logging effects send entries to; default [`StderrLogger`].
#[derive(Debug, Clone, Copy)]
pub struct Logger;

impl Reference for Logger {
    type Value = Arc<dyn crate::Logger>;
    const ID: &'static str = "effect/Logger";

    fn default_value() -> Self::Value {
        Arc::new(StderrLogger)
    }
}

/// The least severe level logged; entries below it are dropped without calling the logger.
/// Default [`LogLevel::Info`].
#[derive(Debug, Clone, Copy)]
pub struct MinimumLogLevel;

impl Reference for MinimumLogLevel {
    type Value = LogLevel;
    const ID: &'static str = "effect/MinimumLogLevel";

    fn default_value() -> LogLevel {
        LogLevel::Info
    }
}

/// The annotations every logged entry carries, by key; default none. Set them with
/// [`Effectful::annotate_logs`](crate::Effectful::annotate_logs).
#[derive(Debug, Clone, Copy)]
pub struct CurrentLogAnnotations;

impl Reference for CurrentLogAnnotations {
    type Value = BTreeMap<String, String>;
    const ID: &'static str = "effect/CurrentLogAnnotations";

    fn default_value() -> Self::Value {
        BTreeMap::new()
    }
}

/// The log spans every logged entry carries, innermost first; default none. Open them with
/// [`Effectful::with_log_span`](crate::Effectful::with_log_span).
#[derive(Debug, Clone, Copy)]
pub struct CurrentLogSpans;

impl Reference for CurrentLogSpans {
    type Value = Vec<LogSpan>;
    const ID: &'static str = "effect/CurrentLogSpans";

    fn default_value() -> Self::Value {
        Vec::new()
    }
}

/// The [`Tracer`](crate::Tracer) that observes [`Effectful::with_span`](crate::Effectful::with_span)
/// spans; default [`NoopTracer`].
#[derive(Debug, Clone, Copy)]
pub struct Tracer;

impl Reference for Tracer {
    type Value = Arc<dyn crate::Tracer>;
    const ID: &'static str = "effect/Tracer";

    fn default_value() -> Self::Value {
        Arc::new(NoopTracer)
    }
}

/// The generator effects draw random numbers from; default a process-wide `SplitMix64`
/// generator seeded by the operating system.
#[derive(Debug, Clone, Copy)]
pub struct Random;

impl Reference for Random {
    type Value = Arc<dyn effect_rt::Random>;
    const ID: &'static str = keys::RANDOM;

    fn default_value() -> Self::Value {
        Arc::new(LiveRandom)
    }
}
