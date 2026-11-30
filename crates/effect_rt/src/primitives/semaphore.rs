use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::RawValue;

struct State {
    permits: usize,
    taken: usize,
}

impl State {
    fn free(&self) -> usize {
        self.permits.saturating_sub(self.taken)
    }

    /// Takes `permits` permits if that many are free.
    fn try_take(&mut self, permits: usize) -> bool {
        let free = self.free() >= permits;
        if free {
            self.taken += permits;
        }
        free
    }
}

struct Inner {
    state: Mutex<State>,
    released: Notify,
}

/// A counting semaphore: Effect's `Semaphore`, erased.
///
/// Fibers take permits, waiting interruptibly while too few are free, and release them.
/// [`RawSemaphore::with_permits`] holds permits for the length of an effect and always releases
/// them. A waiter takes its permits only in the step it proceeds, so an interrupted waiter never
/// holds or loses any.
///
/// ```
/// use effect_rt::{RawContext, RawEffect, RawSemaphore};
///
/// let semaphore = RawSemaphore::new(2);
/// let exit = effect_rt::run_sync(semaphore.with_permits(2, RawEffect::unit()), RawContext::empty());
/// assert!(exit.is_success());
/// assert_eq!(semaphore.available(), 2);
/// ```
#[derive(Clone)]
pub struct RawSemaphore {
    inner: Arc<Inner>,
}

impl RawSemaphore {
    /// A semaphore with `permits` permits, all free.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        let state = Mutex::new(State { permits, taken: 0 });
        Self { inner: Arc::new(Inner { state, released: Notify::new() }) }
    }

    /// How many permits are free now.
    #[must_use]
    pub fn available(&self) -> usize {
        lock(&self.inner.state).free()
    }

    /// Waits, interruptibly, until `permits` permits are free, takes them, and succeeds with
    /// their number (`usize`).
    #[must_use]
    pub fn take(&self, permits: usize) -> RawEffect {
        claim(
            &self.inner,
            |inner| &inner.released,
            move |inner| {
                lock(&inner.state)
                    .try_take(permits)
                    .then(|| RawExit::Success(RawValue::owned(permits)))
            },
        )
    }

    /// Releases `permits` taken permits and returns how many are free.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn release_unsafe(&self, permits: usize) -> usize {
        let free = {
            let mut state = lock(&self.inner.state);
            state.taken = state.taken.saturating_sub(permits);
            state.free()
        };
        if free > 0 {
            self.inner.released.notify_waiters();
        }
        free
    }

    /// [`RawSemaphore::release_unsafe`] as an effect succeeding with the free permits (`usize`).
    #[must_use]
    pub fn release(&self, permits: usize) -> RawEffect {
        let semaphore = self.clone();
        RawEffect::from_fn(move || {
            RawExit::Success(RawValue::owned(semaphore.release_unsafe(permits)))
        })
    }

    /// Changes the total number of permits. Shrinking below the permits taken leaves none free
    /// until enough are released.
    pub fn resize_unsafe(&self, permits: usize) {
        lock(&self.inner.state).permits = permits;
        self.release_unsafe(0);
    }

    /// [`RawSemaphore::resize_unsafe`] as an effect.
    #[must_use]
    pub fn resize(&self, permits: usize) -> RawEffect {
        let semaphore = self.clone();
        RawEffect::from_fn(move || {
            semaphore.resize_unsafe(permits);
            RawExit::unit()
        })
    }

    /// Runs `effect` holding `permits` permits: waits for them interruptibly, takes and releases
    /// them uninterruptibly, and runs `effect` with the caller's interruptibility. The permits
    /// are released however `effect` ends.
    #[must_use]
    pub fn with_permits(&self, permits: usize, effect: RawEffect) -> RawEffect {
        let (take, release) = (self.take(permits), self.release(permits));
        RawEffect::uninterruptible_mask(move |restore| {
            let guarded = restore.apply(effect.clone()).ensuring(release.clone());
            restore.apply(take.clone()).zip_right(guarded)
        })
    }

    /// Runs `effect` holding `permits` permits if they are free now, and `otherwise` if not.
    #[must_use]
    pub fn with_permits_if_available(
        &self,
        permits: usize,
        effect: RawEffect,
        otherwise: RawEffect,
    ) -> RawEffect {
        let (semaphore, release) = (self.clone(), self.release(permits));
        RawEffect::uninterruptible_mask(move |restore| {
            if lock(&semaphore.inner.state).try_take(permits) {
                restore.apply(effect.clone()).ensuring(release.clone())
            } else {
                otherwise.clone()
            }
        })
    }
}

impl fmt::Debug for RawSemaphore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawSemaphore").field("available", &self.available()).finish()
    }
}
