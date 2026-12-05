use std::fmt;
use std::marker::PhantomData;

use effect_rt::{FiberId, FiberRegistry as RawFiberRegistry, RunPolicy};

use super::{close, registry};
use crate::effect::Effect;
use crate::fiber::Fiber;
use crate::scoped::{ScopedEffect, typed_fiber};

/// A set of fibers supervised until the scope it was made in closes.
///
/// [`FiberSet::run`] forks effects into the set; each fiber leaves it when it finishes. Closing
/// the scope interrupts every fiber still in the set and waits for them. [`FiberSet::join`]
/// fails with the first failure of any fiber that ended with more than interruption, and
/// succeeds once the set has closed. Clones share the same set.
pub struct FiberSet<A, E> {
    raw: RawFiberRegistry<FiberId>,
    _marker: PhantomData<fn() -> (A, E)>,
}

impl<A, E> FiberSet<A, E>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// A new set, closed with the current scope.
    pub fn make<E2: Send + Sync + 'static, R: 'static>() -> ScopedEffect<Self, E2, R> {
        let fresh = || Self { raw: registry::<FiberId, E>(), _marker: PhantomData };
        Effect::acquire_release(Effect::sync(fresh), |set: Self, _| close(&set.raw))
    }

    /// Forks `effect` with the caller's context into the set, succeeding with its fiber; a
    /// closed set gives an interrupted fiber instead.
    pub fn run<E2, R>(&self, effect: Effect<A, E, R>) -> Effect<Fiber<A, E>, E2, R> {
        Effect::from_raw_unchecked(typed_fiber::<A, E>(self.raw.run_by_id(effect.into_raw())))
    }

    /// Adds a running `fiber` to the set; a closed set interrupts it.
    pub fn add<E2: Send + Sync + 'static, R: 'static>(
        &self,
        fiber: &Fiber<A, E>,
    ) -> Effect<(), E2, R> {
        let (raw, fiber) = (self.raw.clone(), std::sync::Arc::clone(fiber.as_raw()));
        Effect::sync(move || raw.set(fiber.id(), &fiber, RunPolicy::Replace))
    }

    /// How many fibers are in the set; `0` once it has closed.
    pub fn len<E2: Send + Sync + 'static, R: 'static>(&self) -> Effect<usize, E2, R> {
        let raw = self.raw.clone();
        Effect::sync(move || raw.len())
    }

    /// Whether the set holds no fiber; `true` once it has closed.
    pub fn is_empty<E2: Send + Sync + 'static, R: 'static>(&self) -> Effect<bool, E2, R> {
        let raw = self.raw.clone();
        Effect::sync(move || raw.is_empty())
    }

    /// Waits until the set is empty or closed.
    pub fn await_empty<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.await_empty())
    }

    /// Fails with the first failure of a fiber in the set, or succeeds once the set closes.
    pub fn join<R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.join())
    }

    /// Interrupts every fiber in the set and waits for them; the set stays open.
    pub fn clear<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.clear())
    }
}

impl<A, E> Clone for FiberSet<A, E> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A, E> fmt::Debug for FiberSet<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FiberSet").field(&self.raw).finish()
    }
}
