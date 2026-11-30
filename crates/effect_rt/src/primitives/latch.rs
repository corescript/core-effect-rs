use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::RawValue;

struct State {
    open: bool,
    /// Counts [`RawLatch::release_unsafe`] calls, so a waiter can tell it was released.
    releases: u64,
}

struct Inner {
    state: Mutex<State>,
    changed: Notify,
}

/// A gate fibers wait at until it opens: Effect's `Latch`, erased.
///
/// An open latch lets every waiter through; [`RawLatch::release_unsafe`] lets the current
/// waiters through without opening it. Waiting is interruptible and leaves nothing behind.
///
/// ```
/// use effect_rt::{RawContext, RawLatch};
///
/// let latch = RawLatch::new(false);
/// assert!(latch.open_unsafe());
/// assert!(effect_rt::run_sync(latch.await_(), RawContext::empty()).is_success());
/// ```
#[derive(Clone)]
pub struct RawLatch {
    inner: Arc<Inner>,
}

impl RawLatch {
    /// A latch, open or closed.
    #[must_use]
    pub fn new(open: bool) -> Self {
        let state = Mutex::new(State { open, releases: 0 });
        Self { inner: Arc::new(Inner { state, changed: Notify::new() }) }
    }

    /// Whether the latch is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        lock(&self.inner.state).open
    }

    /// Opens the latch, letting every waiter through; returns whether it was closed.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn open_unsafe(&self) -> bool {
        let opened = !std::mem::replace(&mut lock(&self.inner.state).open, true);
        if opened {
            self.inner.changed.notify_waiters();
        }
        opened
    }

    /// Closes the latch; returns whether it was open.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn close_unsafe(&self) -> bool {
        std::mem::replace(&mut lock(&self.inner.state).open, false)
    }

    /// Lets the fibers waiting now through without opening the latch; returns whether it was
    /// closed.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn release_unsafe(&self) -> bool {
        let mut state = lock(&self.inner.state);
        if state.open {
            return false;
        }
        state.releases = state.releases.wrapping_add(1);
        drop(state);
        self.inner.changed.notify_waiters();
        true
    }

    /// [`RawLatch::open_unsafe`] as an effect succeeding with its `bool`.
    #[must_use]
    pub fn open(&self) -> RawEffect {
        self.effect(Self::open_unsafe)
    }

    /// [`RawLatch::close_unsafe`] as an effect succeeding with its `bool`.
    #[must_use]
    pub fn close(&self) -> RawEffect {
        self.effect(Self::close_unsafe)
    }

    /// [`RawLatch::release_unsafe`] as an effect succeeding with its `bool`.
    #[must_use]
    pub fn release(&self) -> RawEffect {
        self.effect(Self::release_unsafe)
    }

    /// Waits, interruptibly, until the latch opens or releases its waiters.
    #[must_use]
    pub fn await_(&self) -> RawEffect {
        let latch = self.clone();
        // The releases a waiter has seen are read when it starts, so only releases after that
        // let it through.
        RawEffect::suspend(move || {
            let seen = lock(&latch.inner.state).releases;
            claim(
                &latch.inner,
                |inner| &inner.changed,
                move |inner| {
                    let state = lock(&inner.state);
                    (state.open || state.releases != seen).then(RawExit::unit)
                },
            )
        })
    }

    /// Runs `effect` once the latch lets the fiber through.
    #[must_use]
    pub fn when_open(&self, effect: RawEffect) -> RawEffect {
        self.await_().zip_right(effect)
    }

    fn effect(&self, change: fn(&Self) -> bool) -> RawEffect {
        let latch = self.clone();
        RawEffect::from_fn(move || RawExit::Success(RawValue::owned(change(&latch))))
    }
}

impl fmt::Debug for RawLatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawLatch").field("open", &self.is_open()).finish()
    }
}
