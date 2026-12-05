use std::fmt;

use effect_rt::Latch as RawLatch;

use crate::effect::Effect;
use crate::primitives::raw::sync;

/// A gate fibers wait at until it opens: Effect's `Latch`.
///
/// An open latch lets every fiber through at once; [`Latch::release`] lets the fibers waiting
/// now through without opening it. Waiting is interruptible. Clones share the latch.
///
/// ```
/// use effect_std::{Effect, Effectful, Latch};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let latch = Latch::closed();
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
    pub fn make<E, R>(open: bool) -> Effect<Self, E, R> {
        sync(move || Self::new(open))
    }

    /// A latch, open or closed, created synchronously outside any effect.
    #[must_use]
    pub fn new(open: bool) -> Self {
        Self { raw: RawLatch::new(open) }
    }

    /// An open latch, created synchronously outside any effect.
    #[must_use]
    pub fn opened() -> Self {
        Self::new(true)
    }

    /// A closed latch, created synchronously outside any effect.
    #[must_use]
    pub fn closed() -> Self {
        Self::new(false)
    }

    /// Opens the latch, letting every waiter through; succeeds with whether it was closed.
    pub fn open<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.open())
    }

    /// Opens the latch synchronously, outside any effect; returns whether it was closed.
    #[must_use]
    pub fn open_sync(&self) -> bool {
        self.raw.open_sync()
    }

    /// Closes the latch; succeeds with whether it was open.
    pub fn close<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.close())
    }

    /// Closes the latch synchronously, outside any effect; returns whether it was open.
    #[must_use]
    pub fn close_sync(&self) -> bool {
        self.raw.close_sync()
    }

    /// Lets the fibers waiting now through without opening the latch; succeeds with whether it
    /// was closed.
    pub fn release<E, R>(&self) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.release())
    }

    /// Waits, interruptibly, until the latch opens or releases its waiters.
    pub fn wait<E, R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.wait())
    }

    /// Runs `effect` once the latch lets the fiber through.
    pub fn when_open<A, E, R>(&self, effect: Effect<A, E, R>) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.when_open(effect.into_raw()))
    }
}

impl fmt::Debug for Latch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Latch").field(&self.raw).finish()
    }
}
