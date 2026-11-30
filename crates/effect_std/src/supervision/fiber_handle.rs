use std::fmt;
use std::marker::PhantomData;

use effect_rt::{RawFiberRegistry, RegistryRunOptions};

use super::{close, registry};
use crate::effect::Effect;
use crate::fiber::Fiber;
use crate::scoped::{ScopedEffect, typed_fiber};

/// A slot for one fiber, supervised until the scope the handle was made in closes.
///
/// Running an effect interrupts the fiber the handle held, unless `only_if_missing` keeps it.
/// The fiber leaves the handle when it finishes; closing the scope interrupts it.
/// [`FiberHandle::join`] fails with the first failure of a held fiber that ended with more than
/// interruption, and succeeds once the handle has closed. Clones share the same handle.
pub struct FiberHandle<A, E> {
    raw: RawFiberRegistry<()>,
    _marker: PhantomData<fn() -> (A, E)>,
}

impl<A, E> FiberHandle<A, E>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// A new, empty handle, closed with the current scope.
    #[must_use]
    pub fn make<E2: Send + Sync + 'static, R: 'static>() -> ScopedEffect<Self, E2, R> {
        let fresh = || Self { raw: registry::<(), E>(), _marker: PhantomData };
        Effect::acquire_release(Effect::sync(fresh), |handle: Self, _| close(&handle.raw))
    }

    /// Forks `effect` with the caller's context into the handle, interrupting the fiber it
    /// held, and succeeds with the new fiber. With `only_if_missing`, a held fiber stays and the
    /// result is an interrupted fiber. Running in a closed handle interrupts the caller.
    #[must_use]
    pub fn run<E2, R>(
        &self,
        effect: Effect<A, E, R>,
        only_if_missing: bool,
    ) -> Effect<Fiber<A, E>, E2, R> {
        let options = RegistryRunOptions { only_if_missing, interrupt_caller_when_closed: true };
        Effect::from_raw_unchecked(typed_fiber::<A, E>(self.raw.run(
            (),
            effect.into_raw(),
            options,
        )))
    }

    /// The fiber the handle holds. Joining it moves its value out, so only one handle to a
    /// fiber can join it.
    #[must_use]
    pub fn get<E2: Send + Sync + 'static, R: 'static>(&self) -> Effect<Option<Fiber<A, E>>, E2, R> {
        let raw = self.raw.clone();
        Effect::sync(move || raw.get(&()).map(Fiber::from_raw))
    }

    /// Interrupts the held fiber and waits for it.
    #[must_use]
    pub fn clear<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.remove(()))
    }

    /// Waits until the handle holds no fiber, or closes.
    #[must_use]
    pub fn await_empty<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.await_empty())
    }

    /// Fails with the first failure of a held fiber, or succeeds once the handle closes.
    #[must_use]
    pub fn join<R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.join())
    }
}

impl<A, E> Clone for FiberHandle<A, E> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A, E> fmt::Debug for FiberHandle<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FiberHandle").field(&self.raw).finish()
    }
}
