use std::fmt;

use effect_rt::RawLatch;

use crate::effect::Effect;
use crate::primitives::raw::sync;

/// A gate fibers wait at until it opens: Effect's `Latch`.
///
/// An open latch lets every fiber through at once; [`Latch::release`] lets the fibers waiting
/// now through without opening it. Waiting is interruptible. Clones share the latch.
///
/// ```
/// use effect_std::{Effect, Latch};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let latch = Latch::make_unsafe(false);
/// let program: Effect<&str> = latch.open().zip_right(latch.when_open(Effect::succeed("through")));
/// assert_eq!(program.run().await.ok(), Some("through"));
/// # });
/// ```
#[derive(Clone)]
pub struct Latch {
    raw: RawLatch,
}

impl Latch {
    /// An effect that creates a latch, open or closed.
    #[must_use]
    pub fn make<E, R>(open: bool) -> Effect<Self, E, R> {
        sync(move || Self::make_unsafe(open))
    }

    /// A latch, open or closed, created outside any effect.
    #[must_use]
    pub fn make_unsafe(open: bool) -> Self {
        Self { raw: RawLatch::new(open) }
    }

    /// Opens the latch, letting every waiter through; succeeds with whether it was closed.
    #[must_use]
    pub fn open<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.open())
    }

    /// Opens the latch outside any effect; returns whether it was closed.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn open_unsafe(&self) -> bool {
        self.raw.open_unsafe()
    }

    /// Closes the latch; succeeds with whether it was open.
    #[must_use]
    pub fn close<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.close())
    }

    /// Closes the latch outside any effect; returns whether it was open.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn close_unsafe(&self) -> bool {
        self.raw.close_unsafe()
    }

    /// Lets the fibers waiting now through without opening the latch; succeeds with whether it
    /// was closed.
    #[must_use]
    pub fn release<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.release())
    }

    /// Waits, interruptibly, until the latch opens or releases its waiters.
    #[must_use]
    pub fn await_<E, R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.await_())
    }

    /// Runs `effect` once the latch lets the fiber through.
    #[must_use]
    pub fn when_open<A, E, R>(&self, effect: Effect<A, E, R>) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.when_open(effect.into_raw()))
    }
}

impl fmt::Debug for Latch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Latch").field(&self.raw).finish()
    }
}
