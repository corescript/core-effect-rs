use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::Value;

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
/// [`Semaphore::with_permits`] holds permits for the length of an effect and always releases
/// them. A waiter takes its permits only in the step it proceeds, so an interrupted waiter never
/// holds or loses any.
///
/// ```
/// use effect_rt::{Context, Effect, Semaphore};
///
/// let semaphore = Semaphore::new(2);
/// let exit = effect_rt::run_sync(semaphore.with_permits(2, Effect::unit()), Context::empty());
/// assert!(exit.is_success());
/// assert_eq!(semaphore.available(), 2);
/// ```
#[derive(Clone)]
pub struct Semaphore {
    inner: Arc<Inner>,
}

impl Semaphore {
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
    pub fn take(&self, permits: usize) -> Effect {
        claim(
            &self.inner,
            |inner| &inner.released,
            move |inner| {
                lock(&inner.state).try_take(permits).then(|| Exit::Success(Value::owned(permits)))
            },
        )
    }

    /// Releases `permits` taken permits and returns how many are free.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn release_sync(&self, permits: usize) -> usize {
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

    /// [`Semaphore::release_sync`] as an effect succeeding with the free permits (`usize`).
    pub fn release(&self, permits: usize) -> Effect {
        let semaphore = self.clone();
        Effect::from_fn(move || Exit::Success(Value::owned(semaphore.release_sync(permits))))
    }

    /// Changes the total number of permits. Shrinking below the permits taken leaves none free
    /// until enough are released.
    pub fn resize_sync(&self, permits: usize) {
        lock(&self.inner.state).permits = permits;
        self.release_sync(0);
    }

    /// [`Semaphore::resize_sync`] as an effect.
    pub fn resize(&self, permits: usize) -> Effect {
        let semaphore = self.clone();
        Effect::from_fn(move || {
            semaphore.resize_sync(permits);
            Exit::unit()
        })
    }

    /// Runs `effect` holding `permits` permits: waits for them interruptibly, takes and releases
    /// them uninterruptibly, and runs `effect` with the caller's interruptibility. The permits
    /// are released however `effect` ends.
    pub fn with_permits(&self, permits: usize, effect: Effect) -> Effect {
        let (take, release) = (self.take(permits), self.release(permits));
        Effect::uninterruptible_mask(move |restore| {
            let guarded = restore.apply(effect.clone()).ensuring(release.clone());
            restore.apply(take.clone()).zip_right(guarded)
        })
    }

    /// Runs `effect` holding `permits` permits if they are free now, and `otherwise` if not.
    pub fn with_permits_if_available(
        &self,
        permits: usize,
        effect: Effect,
        otherwise: Effect,
    ) -> Effect {
        let (semaphore, release) = (self.clone(), self.release(permits));
        Effect::uninterruptible_mask(move |restore| {
            if lock(&semaphore.inner.state).try_take(permits) {
                restore.apply(effect.clone()).ensuring(release.clone())
            } else {
                otherwise.clone()
            }
        })
    }
}

impl fmt::Debug for Semaphore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Semaphore").field("available", &self.available()).finish()
    }
}
