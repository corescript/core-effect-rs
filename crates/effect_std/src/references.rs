//! The built-in [`Reference`]s the runtime reads. A context that does not set one uses its
//! default.

use std::sync::Arc;

use effect_rt::{Concurrency, LiveClock, MemoMap, TokioScheduler, references as keys};

use crate::context::Reference;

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

/// The context key of the memo map nested `Effect::provide` calls share.
pub(crate) const CURRENT_MEMO_MAP: &str = "effect/CurrentMemoMap";

/// The memo map layers are shared through; a context without one gets a new map at each
/// `Effect::provide`.
#[derive(Debug, Clone, Copy)]
pub struct CurrentMemoMap;

impl Reference for CurrentMemoMap {
    type Value = MemoMap;
    const ID: &'static str = CURRENT_MEMO_MAP;

    fn default_value() -> MemoMap {
        MemoMap::new()
    }
}
