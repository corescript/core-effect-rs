use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::Value;

struct Inner {
    completion: Mutex<Option<Effect>>,
    completed: Notify,
}

/// A single-assignment cell many fibers can wait on: Effect's `Deferred`, erased.
///
/// A deferred completes once, with an effect every waiter then runs: a value cloned per waiter,
/// a failure, or any effect stored with [`Deferred::complete_with`]. Waiting is
/// interruptible, and an interrupted waiter leaves nothing behind.
///
/// ```
/// use effect_rt::{Context, Deferred, Effect, Exit, Value};
///
/// let deferred = Deferred::new();
/// let value = Effect::from_fn(|| Exit::Success(Value::owned(7_u8)));
/// assert!(deferred.complete_with_sync(value));
///
/// let exit = effect_rt::run_sync(deferred.wait(), Context::empty());
/// assert!(matches!(exit, Exit::Success(v) if v.downcast_ref::<u8>() == Some(&7)));
/// ```
#[derive(Clone)]
pub struct Deferred {
    inner: Arc<Inner>,
}

impl Deferred {
    /// An incomplete deferred.
    #[must_use]
    pub fn new() -> Self {
        Self { inner: Arc::new(Inner { completion: Mutex::new(None), completed: Notify::new() }) }
    }

    /// Completes the deferred with `completion`, the effect every waiter runs, unless it is
    /// already complete; returns whether this call completed it.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn complete_with_sync(&self, completion: Effect) -> bool {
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
    pub fn complete_with(&self, completion: Effect) -> Effect {
        let deferred = self.clone();
        Effect::from_fn(move || {
            Exit::Success(Value::owned(deferred.complete_with_sync(completion.clone())))
        })
    }

    /// The effect the deferred completed with, if it has.
    #[must_use]
    pub fn poll(&self) -> Option<Effect> {
        lock(&self.inner.completion).clone()
    }

    /// Whether the deferred has completed.
    #[must_use]
    pub fn is_done(&self) -> bool {
        lock(&self.inner.completion).is_some()
    }

    /// Waits, interruptibly, until the deferred completes, then runs its completion.
    pub fn wait(&self) -> Effect {
        let completed = claim(
            &self.inner,
            |inner| &inner.completed,
            |inner| {
                lock(&inner.completion).clone().map(|effect| Exit::Success(Value::owned(effect)))
            },
        );
        completed.flat_map(|completion| match completion.take::<Effect>() {
            Ok(effect) => effect,
            Err(defect) => Effect::die(defect),
        })
    }
}

impl Default for Deferred {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Deferred {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Deferred").field("done", &self.is_done()).finish()
    }
}
