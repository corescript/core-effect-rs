use std::fmt;
use std::hash::Hash;

use effect_rt::{PartitionedSemaphore as RawPartitionedSemaphore, Semaphore as RawSemaphore};

use crate::Effectful;
use crate::effect::Effect;
use crate::primitives::raw::sync;

/// A counting semaphore: Effect's `Semaphore`.
///
/// [`Semaphore::with_permits`] waits, interruptibly, for permits, holds them while its effect
/// runs, and always releases them, whether the effect succeeds, fails, or is interrupted.
/// Clones share the permits.
///
/// ```
/// use effect_std::{Effect, Semaphore};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let semaphore = Semaphore::new(1);
/// let guarded: Effect<&str> = semaphore.with_permits(1, Effect::succeed("one at a time"));
/// assert_eq!(guarded.run().await.ok(), Some("one at a time"));
/// # });
/// ```
#[derive(Clone)]
pub struct Semaphore {
    raw: RawSemaphore,
}

impl Semaphore {
    /// An effect that creates a semaphore with `permits` permits.
    pub fn make<E, R>(permits: usize) -> Effect<Self, E, R> {
        sync(move || Self::new(permits))
    }

    /// A semaphore with `permits` permits, created synchronously outside any effect.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        Self { raw: RawSemaphore::new(permits) }
    }

    /// Runs `effect` holding `permits` permits: waits for them interruptibly, takes and releases
    /// them uninterruptibly, and runs `effect` with the caller's interruptibility.
    pub fn with_permits<A, E, R>(
        &self,
        permits: usize,
        effect: Effect<A, E, R>,
    ) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.with_permits(permits, effect.into_raw()))
    }

    /// Runs `effect` holding `permits` permits if they are free now, succeeding with `Some` of
    /// its value; succeeds with `None` without running it otherwise.
    pub fn with_permits_if_available<A, E, R>(
        &self,
        permits: usize,
        effect: Effect<A, E, R>,
    ) -> Effect<Option<A>, E, R>
    where
        A: Send + 'static,
        E: Send + Sync + 'static,
        R: 'static,
    {
        let unavailable = Effect::<Option<A>, E, R>::sync(|| None).into_raw();
        let guarded = effect.map(Some).into_raw();
        Effect::from_raw_unchecked(self.raw.with_permits_if_available(
            permits,
            guarded,
            unavailable,
        ))
    }

    /// Waits, interruptibly, for `permits` permits and takes them; succeeds with their number.
    /// The caller releases them with [`Semaphore::release`].
    pub fn take<E, R>(&self, permits: usize) -> Effect<usize, E, R> {
        Effect::from_raw_unchecked(self.raw.take(permits))
    }

    /// Releases `permits` permits; succeeds with how many are free.
    pub fn release<E, R>(&self, permits: usize) -> Effect<usize, E, R> {
        Effect::from_raw_unchecked(self.raw.release(permits))
    }

    /// Changes the total number of permits. Shrinking below the permits taken leaves none free
    /// until enough are released.
    pub fn resize<E, R>(&self, permits: usize) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.resize(permits))
    }
}

impl fmt::Debug for Semaphore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Semaphore").field(&self.raw).finish()
    }
}

/// A semaphore whose permits are shared fairly between partitions identified by keys: Effect's
/// `PartitionedSemaphore`.
///
/// All partitions draw on one pool of permits. While fibers wait, the partitions take turns: the
/// oldest waiter of the partition in turn receives released permits until it holds all it asked
/// for, then the next partition's turn begins, so a busy partition cannot starve a quiet one.
/// Clones share the permits.
///
/// ```
/// use effect_std::{Effect, PartitionedSemaphore};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let uploads = PartitionedSemaphore::new(2);
/// let upload: Effect<&str> = uploads.with_permits("tenant-a", 1, Effect::succeed("uploaded"));
/// assert_eq!(upload.run().await.ok(), Some("uploaded"));
/// # });
/// ```
pub struct PartitionedSemaphore<K> {
    raw: RawPartitionedSemaphore<K>,
}

impl<K> PartitionedSemaphore<K>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
{
    /// An effect that creates a partitioned semaphore with `permits` permits shared by its
    /// partitions.
    pub fn make<E, R>(permits: usize) -> Effect<Self, E, R> {
        sync(move || Self::new(permits))
    }

    /// A partitioned semaphore with `permits` permits shared by its partitions, created
    /// synchronously outside any effect.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        Self { raw: RawPartitionedSemaphore::new(permits) }
    }

    /// Runs `effect` holding `permits` permits for the partition `key`: waits for them
    /// interruptibly, takes and releases them uninterruptibly, and runs `effect` with the
    /// caller's interruptibility. Asking for more permits than the semaphore has never
    /// completes.
    pub fn with_permits<A, E, R>(
        &self,
        key: K,
        permits: usize,
        effect: Effect<A, E, R>,
    ) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.with_permits(key, permits, effect.into_raw()))
    }
}

impl<K> Clone for PartitionedSemaphore<K> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone() }
    }
}

impl<K> fmt::Debug for PartitionedSemaphore<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PartitionedSemaphore").field(&self.raw).finish()
    }
}
