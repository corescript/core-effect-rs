//! The one way every primitive waits: claim under the primitive's lock, or sleep until notified.

use std::pin::pin;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::sync::lock;

/// An effect that ends with the exit `attempt` claims, waiting until it claims one.
///
/// `attempt` runs under the primitive's lock and claims what it returns — an item, permits, a
/// verdict — in the same step. The fiber waits, interruptibly, between attempts, retrying after
/// every [`Notify::notify_waiters`] on the [`Notify`] `signal` selects. See [`or_wait`] for why
/// interruption never drops what was claimed.
pub(crate) fn claim<S, F>(shared: &Arc<S>, signal: fn(&S) -> &Notify, attempt: F) -> RawEffect
where
    S: Send + Sync + 'static,
    F: Fn(&S) -> Option<RawExit> + Send + Sync + 'static,
{
    let (shared, attempt) = (Arc::clone(shared), Arc::new(attempt));
    let (first, first_attempt) = (Arc::clone(&shared), Arc::clone(&attempt));
    or_wait(
        move || first_attempt(&first),
        move || wait(Arc::clone(&shared), signal, Arc::clone(&attempt)),
    )
}

/// An effect that ends with the exit `attempt` returns, or, when it returns `None`, succeeds
/// with the value of the effect `wait` builds.
///
/// The attempt runs synchronously, so the effect completes without suspending — even under
/// `run_sync` — whenever it can. A generator's first poll runs in the step that starts it, and
/// its result, like the value of an effect it yields, reaches the caller without an interruption
/// check in between: whatever `attempt` or `wait` claims, the caller receives.
pub(crate) fn or_wait(
    attempt: impl Fn() -> Option<RawExit> + Send + Sync + 'static,
    wait: impl Fn() -> RawEffect + Send + Sync + 'static,
) -> RawEffect {
    let (attempt, wait) = (Arc::new(attempt), Arc::new(wait));
    RawEffect::generator(move |slot| {
        let (attempt, wait) = (Arc::clone(&attempt), Arc::clone(&wait));
        async move {
            if let Some(exit) = attempt() {
                return exit;
            }
            RawExit::Success(slot.yield_effect(wait()).await)
        }
    })
}

/// An asynchronous effect that waits until `attempt` claims an exit. The claim happens inside
/// the future's poll, which the run loop reports at once, so an interrupted fiber drops the
/// future before it claims anything.
pub(crate) fn wait<S, F>(shared: Arc<S>, signal: fn(&S) -> &Notify, attempt: Arc<F>) -> RawEffect
where
    S: Send + Sync + 'static,
    F: Fn(&S) -> Option<RawExit> + Send + Sync + 'static,
{
    RawEffect::from_future(move || {
        let (shared, attempt) = (Arc::clone(&shared), Arc::clone(&attempt));
        async move { wait_until(signal(&shared), || attempt(&shared)).await }
    })
}

/// Waits until `attempt` succeeds, retrying after every `notify_waiters` on `signal`.
///
/// The waiter registers before each attempt, so a notification between the attempt and the
/// sleep still wakes it; dropping the future deregisters it.
pub(crate) async fn wait_until<T>(signal: &Notify, mut attempt: impl FnMut() -> Option<T>) -> T {
    loop {
        let mut notified = pin!(signal.notified());
        notified.as_mut().enable();
        if let Some(value) = attempt() {
            return value;
        }
        notified.await;
    }
}

/// A value an effect moves out when it runs; a step that cannot use it yet puts it back.
pub(crate) struct Slot<T>(Mutex<Option<T>>);

impl<T> Slot<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(Mutex::new(Some(value)))
    }

    pub(crate) fn take(&self) -> Option<T> {
        lock(&self.0).take()
    }

    pub(crate) fn put(&self, value: T) {
        *lock(&self.0) = Some(value);
    }
}
