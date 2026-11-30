use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use effect_rt::{Concurrency, ForkOptions, RawEffect, RawFiber, RawValue};

use crate::convert::{succeed_once, typed};
use crate::effect::Effect;
use crate::fiber::Fiber;

/// The failure [`Effect::timeout`] adds when an effect does not finish in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TimeoutError;

impl fmt::Display for TimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the effect timed out")
    }
}

impl std::error::Error for TimeoutError {}

fn typed_fiber<A: 'static, E: 'static>(raw: RawEffect) -> RawEffect {
    raw.flat_map(typed(|fiber: Arc<RawFiber>| succeed_once(Fiber::<A, E>::from_raw(fiber))))
}

fn typed_values<A: Send + 'static>(raw: RawEffect) -> RawEffect {
    raw.flat_map(typed(|values: Vec<RawValue>| {
        match values.into_iter().map(RawValue::take::<A>).collect::<Result<Vec<A>, _>>() {
            Ok(values) => succeed_once(values),
            Err(defect) => RawEffect::die(defect),
        }
    }))
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Starts `self` on a child fiber supervised by the running fiber: when the parent finishes,
    /// it interrupts the child and waits for it.
    #[must_use]
    pub fn fork_child<E2>(self) -> Effect<Fiber<A, E>, E2, R> {
        self.fork_child_with(ForkOptions::new())
    }

    /// [`Effect::fork_child`] with Effect 4's fork options.
    #[must_use]
    pub fn fork_child_with<E2>(self, options: ForkOptions) -> Effect<Fiber<A, E>, E2, R> {
        Effect::from_raw_unchecked(typed_fiber::<A, E>(self.raw.fork(options)))
    }

    /// Starts `self` on an unsupervised daemon fiber that outlives the running fiber.
    #[must_use]
    pub fn fork_detach<E2>(self) -> Effect<Fiber<A, E>, E2, R> {
        self.fork_detach_with(ForkOptions::new())
    }

    /// [`Effect::fork_detach`] with Effect 4's fork options.
    #[must_use]
    pub fn fork_detach_with<E2>(self, options: ForkOptions) -> Effect<Fiber<A, E>, E2, R> {
        Effect::from_raw_unchecked(typed_fiber::<A, E>(self.raw.fork_daemon(options)))
    }

    /// Runs `self` and `that` concurrently and succeeds with the first success, interrupting the
    /// other; fails with both causes when neither succeeds.
    #[must_use]
    pub fn race(self, that: Self) -> Self {
        Effect::race_all([self, that])
    }

    /// Runs `self`, failing with [`TimeoutError`] if it does not finish within `duration`; it is
    /// then interrupted.
    #[must_use]
    pub fn timeout(self, duration: Duration) -> Self
    where
        E: From<TimeoutError> + Clone,
    {
        self.timeout_or_else(duration, || Effect::fail(E::from(TimeoutError)))
    }

    /// Runs `self`, succeeding with `None` if it does not finish within `duration`; it is then
    /// interrupted.
    #[must_use]
    pub fn timeout_option(self, duration: Duration) -> Effect<Option<A>, E, R> {
        let finished = self.map(Some);
        let expired = Effect::<(), E, R>::sleep(duration).map(|()| None::<A>);
        Effect::from_raw_unchecked(RawEffect::race_first(vec![finished.raw, expired.raw]))
    }

    /// Runs `self`, running the effect `fallback` builds instead if it does not finish within
    /// `duration`; it is then interrupted.
    #[must_use]
    pub fn timeout_or_else(
        self,
        duration: Duration,
        fallback: impl Fn() -> Self + Send + Sync + 'static,
    ) -> Self {
        self.timeout_option(duration).flat_map(move |finished| match finished {
            Some(value) => Effect::succeed_once(value),
            None => fallback(),
        })
    }
}

impl<E, R> Effect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs every effect, succeeding with their values in input order.
    ///
    /// [`Concurrency::Sequential`] runs them in order on the running fiber; the other modes run
    /// each on a child fiber, and the first failure interrupts the rest.
    #[must_use]
    pub fn all<A: Send + 'static>(
        effects: impl IntoIterator<Item = Effect<A, E, R>>,
        concurrency: Concurrency,
    ) -> Effect<Vec<A>, E, R> {
        let effects = effects.into_iter().map(Effect::into_raw).collect();
        Effect::from_raw_unchecked(typed_values::<A>(RawEffect::all(effects, concurrency)))
    }

    /// Runs the effect `f` builds for each item, succeeding with their values in input order.
    #[must_use]
    pub fn for_each<T, A: Send + 'static>(
        items: impl IntoIterator<Item = T>,
        f: impl Fn(T) -> Effect<A, E, R>,
        concurrency: Concurrency,
    ) -> Effect<Vec<A>, E, R> {
        Self::all(items.into_iter().map(f), concurrency)
    }

    /// Runs every effect concurrently and succeeds with the first success, interrupting the rest;
    /// fails with every cause when none succeeds.
    #[must_use]
    pub fn race_all<A: Send + 'static>(
        effects: impl IntoIterator<Item = Effect<A, E, R>>,
    ) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(RawEffect::race_all(
            effects.into_iter().map(Effect::into_raw).collect(),
        ))
    }
}
