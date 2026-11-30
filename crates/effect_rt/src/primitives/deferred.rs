use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::RawValue;

struct Inner {
    completion: Mutex<Option<RawEffect>>,
    completed: Notify,
}

/// A single-assignment cell many fibers can wait on: Effect's `Deferred`, erased.
///
/// A deferred completes once, with an effect every waiter then runs: a value cloned per waiter,
/// a failure, or any effect stored with [`RawDeferred::complete_with`]. Waiting is
/// interruptible, and an interrupted waiter leaves nothing behind.
///
/// ```
/// use effect_rt::{RawContext, RawDeferred, RawEffect, RawExit, RawValue};
///
/// let deferred = RawDeferred::new();
/// let value = RawEffect::from_fn(|| RawExit::Success(RawValue::owned(7_u8)));
/// assert!(deferred.complete_with_unsafe(value));
///
/// let exit = effect_rt::run_sync(deferred.await_(), RawContext::empty());
/// assert!(matches!(exit, RawExit::Success(v) if v.downcast_ref::<u8>() == Some(&7)));
/// ```
#[derive(Clone)]
pub struct RawDeferred {
    inner: Arc<Inner>,
}

impl RawDeferred {
    /// An incomplete deferred.
    #[must_use]
    pub fn new() -> Self {
        Self { inner: Arc::new(Inner { completion: Mutex::new(None), completed: Notify::new() }) }
    }

    /// Completes the deferred with `completion`, the effect every waiter runs, unless it is
    /// already complete; returns whether this call completed it.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn complete_with_unsafe(&self, completion: RawEffect) -> bool {
        let mut slot = lock(&self.inner.completion);
        if slot.is_some() {
            return false;
        }
        *slot = Some(completion);
        drop(slot);
        self.inner.completed.notify_waiters();
        true
    }

    /// An effect that completes the deferred with `completion` and succeeds with whether it did
    /// (`bool`).
    #[must_use]
    pub fn complete_with(&self, completion: RawEffect) -> RawEffect {
        let deferred = self.clone();
        RawEffect::from_fn(move || {
            RawExit::Success(RawValue::owned(deferred.complete_with_unsafe(completion.clone())))
        })
    }

    /// The effect the deferred completed with, if it has.
    #[must_use]
    pub fn poll_unsafe(&self) -> Option<RawEffect> {
        lock(&self.inner.completion).clone()
    }

    /// Whether the deferred has completed.
    #[must_use]
    pub fn is_done_unsafe(&self) -> bool {
        lock(&self.inner.completion).is_some()
    }

    /// Waits, interruptibly, until the deferred completes, then runs its completion.
    #[must_use]
    pub fn await_(&self) -> RawEffect {
        let completed = claim(
            &self.inner,
            |inner| &inner.completed,
            |inner| {
                lock(&inner.completion)
                    .clone()
                    .map(|effect| RawExit::Success(RawValue::owned(effect)))
            },
        );
        completed.flat_map(|completion| match completion.take::<RawEffect>() {
            Ok(effect) => effect,
            Err(defect) => RawEffect::die(defect),
        })
    }
}

impl Default for RawDeferred {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RawDeferred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawDeferred").field("done", &self.is_done_unsafe()).finish()
    }
}
