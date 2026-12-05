use effect_rt::{Effect as RawEffect, Exit as RawExit, Value as RawValue};

use crate::convert::mismatch;
use crate::effect::Effect;
use crate::primitives::queue::{Queue, QueueError};
use crate::primitives::raw::{convert, items, optional};

/// The consumer side of a queue: taking items and observing the end.
pub trait Dequeue<A, E> {
    /// Waits, interruptibly, for an item and succeeds with it. Once the queue has ended or
    /// failed and every item has been taken, fails with [`QueueError::Done`] or
    /// [`QueueError::Error`]; after a shutdown, is interrupted.
    #[must_use = "this operation does nothing until run"]
    fn take<R>(&self) -> Effect<A, QueueError<E>, R>;

    /// Waits, interruptibly, for at least one item and succeeds with every buffered item.
    /// Fails like [`Dequeue::take`].
    #[must_use = "this operation does nothing until run"]
    fn take_all<R>(&self) -> Effect<Vec<A>, QueueError<E>, R>;

    /// Waits, interruptibly, until at least `min` items are buffered (at most the capacity), then
    /// succeeds with up to `max` of them. A queue that has ended or failed yields what is left
    /// without waiting for `min`; a `min` of `0` takes what is buffered without waiting. Fails
    /// like [`Dequeue::take`] once nothing is left.
    #[must_use = "this operation does nothing until run"]
    fn take_between<R>(&self, min: usize, max: usize) -> Effect<Vec<A>, QueueError<E>, R>;

    /// Takes an item if one is buffered, without waiting; `None` otherwise.
    #[must_use = "this operation does nothing until run"]
    fn poll<E2, R>(&self) -> Effect<Option<A>, E2, R>;

    /// Waits, interruptibly, for an item and succeeds with a clone of it, leaving it in the
    /// queue. Fails like [`Dequeue::take`].
    #[must_use = "this operation does nothing until run"]
    fn peek<R>(&self) -> Effect<A, QueueError<E>, R>
    where
        A: Clone + Sync;

    /// Takes every buffered item without waiting; none once the queue is done.
    #[must_use = "this operation does nothing until run"]
    fn clear<E2, R>(&self) -> Effect<Vec<A>, E2, R>;

    /// Waits, interruptibly, until the queue is done: ended or failed with every item taken, or
    /// shut down.
    #[must_use = "this operation does nothing until run"]
    fn await_shutdown<E2, R>(&self) -> Effect<(), E2, R>;
}

impl<A, E> Dequeue<A, E> for Queue<A, E>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    fn take<R>(&self) -> Effect<A, QueueError<E>, R> {
        Effect::from_raw_unchecked(self.raw.take())
    }

    fn take_all<R>(&self) -> Effect<Vec<A>, QueueError<E>, R> {
        self.take_between(1, usize::MAX)
    }

    fn take_between<R>(&self, min: usize, max: usize) -> Effect<Vec<A>, QueueError<E>, R> {
        Effect::from_raw_unchecked(convert(self.raw.take_between(min, max), items::<A>))
    }

    fn poll<E2, R>(&self) -> Effect<Option<A>, E2, R> {
        let raw = self.raw.clone();
        Effect::from_raw_unchecked(RawEffect::from_fn(move || {
            RawExit::Success(optional::<A>(raw.poll()))
        }))
    }

    fn peek<R>(&self) -> Effect<A, QueueError<E>, R>
    where
        A: Clone + Sync,
    {
        Effect::from_raw_unchecked(self.raw.peek(|item| match item.downcast_ref::<A>() {
            Some(item) => RawExit::Success(RawValue::owned(item.clone())),
            None => RawExit::die(mismatch::<A>(item.type_name())),
        }))
    }

    fn clear<E2, R>(&self) -> Effect<Vec<A>, E2, R> {
        Effect::from_raw_unchecked(convert(self.raw.clear(), items::<A>))
    }

    fn await_shutdown<E2, R>(&self) -> Effect<(), E2, R> {
        Effect::from_raw_unchecked(self.raw.await_done())
    }
}
