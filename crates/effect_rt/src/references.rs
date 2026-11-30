//! The context keys of the references the runtime itself reads, and their defaults.
//!
//! Each reference is stored in a [`RawContext`] as an `Arc` of its value under its key; a
//! context without the key uses the default. `effect_std` exposes the same references, typed.

use std::sync::Arc;

use crate::clock::{Clock, LiveClock};
use crate::concurrency::Concurrency;
use crate::context::RawContext;
use crate::random::{LiveRandom, Random};
use crate::scheduler::{Scheduler, TokioScheduler};

/// The [`Clock`] effects sleep on and read time from; value `Arc<dyn Clock>`, default [`LiveClock`].
pub const CLOCK: &str = "effect/Clock";

/// The [`Scheduler`] fibers fork onto; value `Arc<dyn Scheduler>`, default [`TokioScheduler`].
pub const SCHEDULER: &str = "effect/Scheduler";

/// How many steps a fiber runs before yielding to other tasks; value `usize`, default
/// [`DEFAULT_MAX_OPS_BEFORE_YIELD`].
pub const MAX_OPS_BEFORE_YIELD: &str = "effect/MaxOpsBeforeYield";

/// The concurrency [`Concurrency::Inherit`] resolves to; value [`Concurrency`], default
/// [`Concurrency::Unbounded`].
pub const CURRENT_CONCURRENCY: &str = "effect/CurrentConcurrency";

/// The [`Random`] generator effects draw numbers from; value `Arc<dyn Random>`, default
/// [`LiveRandom`].
pub const RANDOM: &str = "effect/Random";

/// Steps a fiber runs before yielding when the context does not say otherwise.
pub const DEFAULT_MAX_OPS_BEFORE_YIELD: usize = 2048;

/// The clock in `context`.
#[must_use]
pub fn clock(context: &RawContext) -> Arc<dyn Clock> {
    context
        .get_as::<Arc<dyn Clock>>(CLOCK)
        .map_or_else(|| Arc::new(LiveClock) as Arc<dyn Clock>, |clock| Arc::clone(&clock))
}

/// The random generator in `context`.
#[must_use]
pub fn random(context: &RawContext) -> Arc<dyn Random> {
    context
        .get_as::<Arc<dyn Random>>(RANDOM)
        .map_or_else(|| Arc::new(LiveRandom) as Arc<dyn Random>, |random| Arc::clone(&random))
}

/// The scheduler in `context`.
#[must_use]
pub fn scheduler(context: &RawContext) -> Arc<dyn Scheduler> {
    context.get_as::<Arc<dyn Scheduler>>(SCHEDULER).map_or_else(
        || Arc::new(TokioScheduler::current()) as Arc<dyn Scheduler>,
        |scheduler| Arc::clone(&scheduler),
    )
}

/// The yield interval in `context`, at least one step.
#[must_use]
pub fn max_ops_before_yield(context: &RawContext) -> usize {
    context
        .get_as::<usize>(MAX_OPS_BEFORE_YIELD)
        .map_or(DEFAULT_MAX_OPS_BEFORE_YIELD, |ops| (*ops).max(1))
}

/// The concurrency in `context`.
#[must_use]
pub fn current_concurrency(context: &RawContext) -> Concurrency {
    context
        .get_as::<Concurrency>(CURRENT_CONCURRENCY)
        .map_or(Concurrency::Unbounded, |concurrency| *concurrency)
}
