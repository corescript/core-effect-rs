use std::fmt;

use crate::effect::Effect;
use crate::primitives::raw::sync;
use crate::primitives::refs::Ref;
use crate::primitives::semaphore::Semaphore;

/// A mutable cell whose updates may run effects: Effect's `SynchronizedRef`.
///
/// Writes hold the cell's single permit, so an effectful update runs to completion before the
/// next write starts; a fiber waiting for the permit can be interrupted. Reads do not wait.
/// Clones share the cell.
///
/// ```
/// use std::convert::Infallible;
/// use effect_std::{Effect, SynchronizedRef};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let balance = SynchronizedRef::make_unsafe(10_i64);
/// let withdraw: Effect<i64, String> = balance.update_and_get_effect(|current| {
///     if current >= 4 { Effect::succeed(current - 4) } else { Effect::fail(String::from("short")) }
/// });
/// assert_eq!(withdraw.run().await.ok(), Some(6));
/// # });
/// ```
pub struct SynchronizedRef<A> {
    cell: Ref<A>,
    permit: Semaphore,
}

impl<A> SynchronizedRef<A>
where
    A: Clone + Send + Sync + 'static,
{
    /// An effect that creates a `SynchronizedRef` holding a clone of `value`.
    #[must_use]
    pub fn make<E, R>(value: A) -> Effect<Self, E, R> {
        sync(move || Self::make_unsafe(value.clone()))
    }

    /// A `SynchronizedRef` holding `value`, created outside any effect.
    #[must_use]
    pub fn make_unsafe(value: A) -> Self {
        Self { cell: Ref::make_unsafe(value), permit: Semaphore::make_unsafe(1) }
    }

    /// Succeeds with a clone of the current value, without waiting for a running update.
    #[must_use]
    pub fn get<E, R>(&self) -> Effect<A, E, R> {
        self.cell.get()
    }

    /// Replaces the value with a clone of `value`.
    #[must_use]
    pub fn set<E, R>(&self, value: A) -> Effect<(), E, R> {
        self.locked(self.cell.set(value))
    }

    /// Replaces the value with a clone of `value` and succeeds with the previous one.
    #[must_use]
    pub fn get_and_set<E, R>(&self, value: A) -> Effect<A, E, R> {
        self.locked(self.cell.get_and_set(value))
    }

    /// Replaces the value with what `f` computes from it.
    #[must_use]
    pub fn update<E, R>(&self, f: impl Fn(&A) -> A + Send + Sync + 'static) -> Effect<(), E, R> {
        self.locked(self.cell.update(f))
    }

    /// Replaces the value with the second element `f` computes from it and succeeds with the
    /// first.
    #[must_use]
    pub fn modify<B: Send + 'static, E, R>(
        &self,
        f: impl Fn(&A) -> (B, A) + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        self.locked(self.cell.modify(f))
    }

    /// Replaces the value with the value of the effect `f` builds from it; a failure leaves the
    /// value unchanged.
    #[must_use]
    pub fn update_effect<E, R>(
        &self,
        f: impl Fn(A) -> Effect<A, E, R> + Send + Sync + 'static,
    ) -> Effect<(), E, R>
    where
        E: Send + Sync + 'static,
        R: 'static,
    {
        let cell = self.cell.clone();
        self.locked(self.cell.get().flat_map(move |value| {
            let cell = cell.clone();
            f(value).flat_map(move |next| cell.set(next))
        }))
    }

    /// [`SynchronizedRef::update_effect`], succeeding with the new value.
    #[must_use]
    pub fn update_and_get_effect<E, R>(
        &self,
        f: impl Fn(A) -> Effect<A, E, R> + Send + Sync + 'static,
    ) -> Effect<A, E, R>
    where
        E: Send + Sync + 'static,
        R: 'static,
    {
        let cell = self.cell.clone();
        self.locked(self.cell.get().flat_map(move |value| {
            let cell = cell.clone();
            f(value).flat_map(move |next| cell.set(next.clone()).as_value(next))
        }))
    }

    /// [`SynchronizedRef::update_effect`], succeeding with the previous value.
    #[must_use]
    pub fn get_and_update_effect<E, R>(
        &self,
        f: impl Fn(A) -> Effect<A, E, R> + Send + Sync + 'static,
    ) -> Effect<A, E, R>
    where
        E: Send + Sync + 'static,
        R: 'static,
    {
        let cell = self.cell.clone();
        self.locked(self.cell.get().flat_map(move |previous| {
            let cell = cell.clone();
            let next = f(previous.clone());
            next.flat_map(move |next| cell.set(next).as_value(previous.clone()))
        }))
    }

    /// Runs the effect `f` builds from the value, replaces the value with the second element of
    /// its result, and succeeds with the first; a failure leaves the value unchanged.
    #[must_use]
    pub fn modify_effect<B: Send + 'static, E, R>(
        &self,
        f: impl Fn(A) -> Effect<(B, A), E, R> + Send + Sync + 'static,
    ) -> Effect<B, E, R>
    where
        E: Send + Sync + 'static,
        R: 'static,
    {
        let cell = self.cell.clone();
        self.locked(self.cell.get().flat_map(move |value| {
            let cell = cell.clone();
            f(value).flat_map(move |(result, next)| {
                cell.set(next).zip_right(Effect::succeed_once(result))
            })
        }))
    }

    /// [`SynchronizedRef::modify_effect`] whose effect may leave the value unchanged by
    /// returning `None` as the second element.
    #[must_use]
    pub fn modify_some_effect<B: Send + 'static, E, R>(
        &self,
        f: impl Fn(A) -> Effect<(B, Option<A>), E, R> + Send + Sync + 'static,
    ) -> Effect<B, E, R>
    where
        E: Send + Sync + 'static,
        R: 'static,
    {
        let cell = self.cell.clone();
        self.locked(self.cell.get().flat_map(move |value| {
            let cell = cell.clone();
            f(value).flat_map(move |(result, next)| match next {
                Some(next) => cell.set(next).zip_right(Effect::succeed_once(result)),
                None => Effect::succeed_once(result),
            })
        }))
    }
}

impl<A> SynchronizedRef<A> {
    /// `effect`, run holding the cell's single permit.
    fn locked<B, E, R>(&self, effect: Effect<B, E, R>) -> Effect<B, E, R> {
        self.permit.with_permits(1, effect)
    }
}

impl<A> Clone for SynchronizedRef<A> {
    fn clone(&self) -> Self {
        Self { cell: self.cell.clone(), permit: self.permit.clone() }
    }
}

impl<A: fmt::Debug> fmt::Debug for SynchronizedRef<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SynchronizedRef").field("cell", &self.cell).finish_non_exhaustive()
    }
}
