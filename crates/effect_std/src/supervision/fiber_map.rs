use std::fmt;
use std::hash::Hash;
use std::marker::PhantomData;

use effect_rt::{RawFiberRegistry, RegistryRunOptions};

use super::{close, registry};
use crate::effect::Effect;
use crate::fiber::Fiber;
use crate::scoped::{ScopedEffect, typed_fiber};

/// Fibers supervised by key until the scope the map was made in closes.
///
/// Running an effect under a key that holds a fiber interrupts that fiber, unless
/// `only_if_missing` keeps it. A fiber leaves the map when it finishes; closing the scope
/// interrupts every fiber and waits for them. [`FiberMap::join`] fails with the first failure
/// of any fiber that ended with more than interruption, and succeeds once the map has closed.
/// Clones share the same map.
pub struct FiberMap<K, A, E> {
    raw: RawFiberRegistry<K>,
    _marker: PhantomData<fn() -> (A, E)>,
}

impl<K, A, E> FiberMap<K, A, E>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// A new map, closed with the current scope.
    #[must_use]
    pub fn make<E2: Send + Sync + 'static, R: 'static>() -> ScopedEffect<Self, E2, R> {
        let fresh = || Self { raw: registry::<K, E>(), _marker: PhantomData };
        Effect::acquire_release(Effect::sync(fresh), |map: Self, _| close(&map.raw))
    }

    /// Forks `effect` with the caller's context under `key`, interrupting the fiber the key
    /// held, and succeeds with the new fiber. With `only_if_missing`, a held key keeps its fiber
    /// and the result is an interrupted fiber. Running in a closed map interrupts the caller.
    #[must_use]
    pub fn run<E2, R>(
        &self,
        key: K,
        effect: Effect<A, E, R>,
        only_if_missing: bool,
    ) -> Effect<Fiber<A, E>, E2, R> {
        let options = RegistryRunOptions { only_if_missing, interrupt_caller_when_closed: true };
        Effect::from_raw_unchecked(typed_fiber::<A, E>(self.raw.run(
            key,
            effect.into_raw(),
            options,
        )))
    }

    /// The fiber `key` holds. Joining it moves its value out, so only one handle to a fiber
    /// can join it.
    #[must_use]
    pub fn get<E2: Send + Sync + 'static, R: 'static>(
        &self,
        key: &K,
    ) -> Effect<Option<Fiber<A, E>>, E2, R> {
        let (raw, key) = (self.raw.clone(), key.clone());
        Effect::sync(move || raw.get(&key).map(Fiber::from_raw))
    }

    /// Whether `key` holds a fiber.
    #[must_use]
    pub fn has<E2: Send + Sync + 'static, R: 'static>(&self, key: &K) -> Effect<bool, E2, R> {
        let (raw, key) = (self.raw.clone(), key.clone());
        Effect::sync(move || raw.has(&key))
    }

    /// Interrupts the fiber `key` holds and waits for it.
    #[must_use]
    pub fn remove<E2, R>(&self, key: &K) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.remove(key.clone()))
    }

    /// How many keys hold a fiber; `0` once the map has closed.
    #[must_use]
    pub fn size<E2: Send + Sync + 'static, R: 'static>(&self) -> Effect<usize, E2, R> {
        let raw = self.raw.clone();
        Effect::sync(move || raw.size())
    }

    /// Waits until no key holds a fiber, or the map closes.
    #[must_use]
    pub fn await_empty<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.await_empty())
    }

    /// Fails with the first failure of a fiber in the map, or succeeds once the map closes.
    #[must_use]
    pub fn join<R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.join())
    }

    /// Interrupts every fiber in the map and waits for them; the map stays open.
    #[must_use]
    pub fn clear<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.clear())
    }
}

impl<K, A, E> Clone for FiberMap<K, A, E> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<K, A, E> fmt::Debug for FiberMap<K, A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FiberMap").field(&self.raw).finish()
    }
}
