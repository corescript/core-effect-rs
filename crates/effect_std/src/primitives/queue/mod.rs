mod dequeue;
mod enqueue;

use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;

use effect_rt::{Queue as RawQueue, QueueStrategy};

use crate::effect::Effect;
use crate::primitives::raw::sync;

pub use dequeue::Dequeue;
pub use enqueue::Enqueue;

/// Why taking from a [`Queue`] failed: it ended, or it failed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum QueueError<E> {
    /// The queue ended gracefully ([`Enqueue::end`]) and every item has been taken.
    Done,
    /// The queue failed with this error ([`Enqueue::fail`]) and every item has been taken.
    Error(E),
}

impl<E: fmt::Display> fmt::Display for QueueError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Done => f.write_str("the queue is done"),
            Self::Error(error) => write!(f, "the queue failed: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for QueueError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Done => None,
            Self::Error(error) => Some(error),
        }
    }
}

/// An asynchronous queue that ends gracefully or with a typed failure: Effect 4's `Queue`.
///
/// Producers offer items through [`Enqueue`]; consumers take them through [`Dequeue`]. A bounded
/// queue applies its [`QueueStrategy`] when full: [`Suspend`](QueueStrategy::Suspend) makes
/// offers wait, [`Dropping`](QueueStrategy::Dropping) rejects them, and
/// [`Sliding`](QueueStrategy::Sliding) drops the oldest item. Ending or failing the queue stops
/// new offers; consumers still take the items already offered, then every take fails with
/// [`QueueError::Done`] or [`QueueError::Error`].
///
/// Every wait is interruptible, and interruption never loses a buffered item or leaves a waiter
/// behind. Items move through the queue, so they need not be `Clone`; the failure is cloned for
/// each taker. Clones share the queue.
///
/// ```
/// use effect_std::{Dequeue, Effect, Effectful, Enqueue, Queue, QueueError};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let program: Effect<(Vec<u8>, bool), QueueError<String>> = Effect::generator(|y| async move {
///     let queue: Queue<u8, String> = y.run(Queue::bounded(4)).await;
///     y.run(queue.offer_all([1, 2, 3])).await;
///     y.run(queue.end()).await;
///     let items = y.run(queue.take_all()).await;
///     let after_end = y.run(queue.take().result()).await;
///     Ok((items, matches!(after_end, Err(QueueError::Done))))
/// });
/// assert_eq!(program.run().await.ok(), Some((vec![1, 2, 3], true)));
/// # });
/// ```
pub struct Queue<A, E = Infallible> {
    raw: RawQueue,
    _marker: PhantomData<fn(A) -> Result<A, E>>,
}

impl<A, E> Queue<A, E>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// An effect that creates a queue holding at most `capacity` items, applying `strategy`
    /// when full.
    pub fn make<E2, R>(capacity: usize, strategy: QueueStrategy) -> Effect<Self, E2, R> {
        sync(move || Self::new(capacity, strategy))
    }

    /// A queue holding at most `capacity` items, applying `strategy` when full, created
    /// synchronously outside any effect.
    #[must_use]
    pub fn new(capacity: usize, strategy: QueueStrategy) -> Self {
        Self::from_raw(RawQueue::new(Some(capacity), strategy))
    }

    /// An effect that creates a queue whose offers wait while it holds `capacity` items.
    pub fn bounded<E2, R>(capacity: usize) -> Effect<Self, E2, R> {
        Self::make(capacity, QueueStrategy::Suspend)
    }

    /// An effect that creates a queue without a capacity; offers never wait.
    pub fn unbounded<E2, R>() -> Effect<Self, E2, R> {
        sync(|| Self::from_raw(RawQueue::new(None, QueueStrategy::Suspend)))
    }

    /// An effect that creates a queue that rejects offers while it holds `capacity` items.
    pub fn dropping<E2, R>(capacity: usize) -> Effect<Self, E2, R> {
        Self::make(capacity, QueueStrategy::Dropping)
    }

    /// An effect that creates a queue that drops its oldest item to accept an offer while it
    /// holds `capacity` items.
    pub fn sliding<E2, R>(capacity: usize) -> Effect<Self, E2, R> {
        Self::make(capacity, QueueStrategy::Sliding)
    }

    /// The most items the queue holds; `None` when unbounded.
    #[must_use]
    pub fn capacity(&self) -> Option<usize> {
        self.raw.capacity()
    }

    /// Succeeds with how many items the queue holds; `0` once it is done.
    pub fn len<E2, R>(&self) -> Effect<usize, E2, R> {
        let raw = self.raw.clone();
        sync(move || raw.len_sync())
    }

    /// Succeeds with whether the queue holds no items.
    pub fn is_empty<E2, R>(&self) -> Effect<bool, E2, R> {
        let raw = self.raw.clone();
        sync(move || raw.len_sync() == 0)
    }

    /// Succeeds with whether the queue holds as many items as its capacity.
    pub fn is_full<E2, R>(&self) -> Effect<bool, E2, R> {
        let raw = self.raw.clone();
        sync(move || raw.capacity() == Some(raw.len_sync()))
    }
}

impl<A, E> Queue<A, E> {
    fn from_raw(raw: RawQueue) -> Self {
        Self { raw, _marker: PhantomData }
    }
}

impl<A, E> Clone for Queue<A, E> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A, E> fmt::Debug for Queue<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Queue").field(&self.raw).finish()
    }
}
