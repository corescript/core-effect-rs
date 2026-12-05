use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::Value;

struct State {
    open: bool,
    /// Counts [`Latch::release_sync`] calls, so a waiter can tell it was released.
    releases: u64,
}

struct Inner {
    state: Mutex<State>,
    changed: Notify,
}

/// A gate fibers wait at until it opens: Effect's `Latch`, erased.
///
/// An open latch lets every waiter through; [`Latch::release_sync`] lets the current
/// waiters through without opening it. Waiting is interruptible and leaves nothing behind.
///
/// ```
/// use effect_rt::{Context, Latch};
///
/// let latch = Latch::new(false);
/// assert!(latch.open_sync());
/// assert!(effect_rt::run_sync(latch.wait(), Context::empty()).is_success());
/// ```
#[derive(Clone)]
pub struct Latch {
    inner: Arc<Inner>,
}

impl Latch {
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
    pub fn open_sync(&self) -> bool {
        let opened = !std::mem::replace(&mut lock(&self.inner.state).open, true);
        if opened {
            self.inner.changed.notify_waiters();
        }
        opened
    }

    /// Closes the latch; returns whether it was open.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn close_sync(&self) -> bool {
        std::mem::replace(&mut lock(&self.inner.state).open, false)
    }

    /// Lets the fibers waiting now through without opening the latch; returns whether it was
    /// closed.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn release_sync(&self) -> bool {
        let mut state = lock(&self.inner.state);
        if state.open {
            return false;
        }
        state.releases = state.releases.wrapping_add(1);
        drop(state);
        self.inner.changed.notify_waiters();
        true
    }

    /// [`Latch::open_sync`] as an effect succeeding with its `bool`.
    pub fn open(&self) -> Effect {
        self.effect(Self::open_sync)
    }

    /// [`Latch::close_sync`] as an effect succeeding with its `bool`.
    pub fn close(&self) -> Effect {
        self.effect(Self::close_sync)
    }

    /// [`Latch::release_sync`] as an effect succeeding with its `bool`.
    pub fn release(&self) -> Effect {
        self.effect(Self::release_sync)
    }

    /// Waits, interruptibly, until the latch opens or releases its waiters.
    pub fn wait(&self) -> Effect {
        let latch = self.clone();
        // The releases a waiter has seen are read when it starts, so only releases after that
        // let it through.
        Effect::suspend(move || {
            let seen = lock(&latch.inner.state).releases;
            claim(
                &latch.inner,
                |inner| &inner.changed,
                move |inner| {
                    let state = lock(&inner.state);
                    (state.open || state.releases != seen).then(Exit::unit)
                },
            )
        })
    }

    /// Runs `effect` once the latch lets the fiber through.
    pub fn when_open(&self, effect: Effect) -> Effect {
        self.wait().zip_right(effect)
    }

    fn effect(&self, change: fn(&Self) -> bool) -> Effect {
        let latch = self.clone();
        Effect::from_fn(move || Exit::Success(Value::owned(change(&latch))))
    }
}

impl fmt::Debug for Latch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Latch").field("open", &self.is_open()).finish()
    }
}
