use std::fmt;
use std::mem;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::effect::Effect;
use crate::primitives::raw::sync;

/// A mutable cell that effects read and update atomically: Effect's `Ref`.
///
/// Every operation runs synchronously under the cell's lock, so concurrent updates never
/// interleave; update functions receive the current value by reference and must not call back
/// into the same `Ref`. Clones share the cell. Effects that read or update a `Ref` cannot fail
/// and need no service, so they are generic over the failure type and environment.
///
/// ```
/// use effect_std::{Effect, Ref};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let counter = Ref::make_unsafe(1_u32);
/// let program: Effect<u32> = counter.update(|n| n + 1).zip_right(counter.get());
/// assert_eq!(program.run().await.ok(), Some(2));
/// # });
/// ```
pub struct Ref<A> {
    cell: Arc<RwLock<A>>,
}

impl<A> Ref<A>
where
    A: Clone + Send + Sync + 'static,
{
    /// An effect that creates a `Ref` holding a clone of `value`.
    #[must_use]
    pub fn make<E, R>(value: A) -> Effect<Self, E, R> {
        sync(move || Self::make_unsafe(value.clone()))
    }

    /// A `Ref` holding `value`, created outside any effect.
    #[must_use]
    pub fn make_unsafe(value: A) -> Self {
        Self { cell: Arc::new(RwLock::new(value)) }
    }

    /// Succeeds with a clone of the current value.
    #[must_use]
    pub fn get<E, R>(&self) -> Effect<A, E, R> {
        let cell = self.clone();
        sync(move || cell.read().clone())
    }

    /// Replaces the value with a clone of `value`.
    #[must_use]
    pub fn set<E, R>(&self, value: A) -> Effect<(), E, R> {
        let cell = self.clone();
        sync(move || *cell.write() = value.clone())
    }

    /// Replaces the value with a clone of `value` and succeeds with the previous one.
    #[must_use]
    pub fn get_and_set<E, R>(&self, value: A) -> Effect<A, E, R> {
        let cell = self.clone();
        sync(move || mem::replace(&mut *cell.write(), value.clone()))
    }

    /// Replaces the value with what `f` computes from it.
    #[must_use]
    pub fn update<E, R>(&self, f: impl Fn(&A) -> A + Send + Sync + 'static) -> Effect<(), E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            *value = f(&value);
        })
    }

    /// Replaces the value with what `f` computes from it and succeeds with the new value.
    #[must_use]
    pub fn update_and_get<E, R>(
        &self,
        f: impl Fn(&A) -> A + Send + Sync + 'static,
    ) -> Effect<A, E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            *value = f(&value);
            value.clone()
        })
    }

    /// Replaces the value with what `f` computes from it and succeeds with the previous value.
    #[must_use]
    pub fn get_and_update<E, R>(
        &self,
        f: impl Fn(&A) -> A + Send + Sync + 'static,
    ) -> Effect<A, E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            let next = f(&value);
            mem::replace(&mut *value, next)
        })
    }

    /// Replaces the value with the second element `f` computes from it and succeeds with the
    /// first.
    #[must_use]
    pub fn modify<B: Send + 'static, E, R>(
        &self,
        f: impl Fn(&A) -> (B, A) + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            let (result, next) = f(&value);
            *value = next;
            result
        })
    }

    /// Replaces the value with what `f` computes from it, when `f` returns `Some`.
    #[must_use]
    pub fn update_some<E, R>(
        &self,
        f: impl Fn(&A) -> Option<A> + Send + Sync + 'static,
    ) -> Effect<(), E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            if let Some(next) = f(&value) {
                *value = next;
            }
        })
    }

    /// Succeeds with the first element `f` computes from the value, replacing the value with the
    /// second when it is `Some`.
    #[must_use]
    pub fn modify_some<B: Send + 'static, E, R>(
        &self,
        f: impl Fn(&A) -> (B, Option<A>) + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        let cell = self.clone();
        sync(move || {
            let mut value = cell.write();
            let (result, next) = f(&value);
            if let Some(next) = next {
                *value = next;
            }
            result
        })
    }
}

impl<A> Ref<A> {
    // A panicking update leaves the lock poisoned but the value unchanged, so poisoning is
    // ignored.
    fn read(&self) -> RwLockReadGuard<'_, A> {
        self.cell.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, A> {
        self.cell.write().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<A> Clone for Ref<A> {
    fn clone(&self) -> Self {
        Self { cell: Arc::clone(&self.cell) }
    }
}

impl<A: fmt::Debug> fmt::Debug for Ref<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Ref").field(&*self.read()).finish()
    }
}
