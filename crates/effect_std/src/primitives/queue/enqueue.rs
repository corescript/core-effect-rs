use effect_rt::{Cause as RawCause, Failure as RawFailure, Value as RawValue};

use crate::cause::Cause;
use crate::convert::cause_to_raw;
use crate::effect::Effect;
use crate::primitives::queue::{Queue, QueueError};
use crate::primitives::raw::{convert, items};

/// The cause each taker of an ended queue fails with.
fn done<E: Send + Sync + 'static>() -> RawCause {
    RawCause::fail(RawFailure::new(QueueError::<E>::Done))
}

/// Builds, for each taker, the cause of a queue failed with `cause`.
fn failed<E>(cause: Cause<E>) -> impl Fn() -> RawCause + Send + Sync + 'static
where
    E: Clone + Send + Sync + 'static,
{
    move || cause_to_raw(cause.clone().map_error(QueueError::Error))
}

/// The producer side of a queue: offering items and ending the queue.
pub trait Enqueue<A, E> {
    /// Offers `value` and succeeds with whether the queue accepted it. A full suspending queue
    /// waits, interruptibly, for room, and interruption withdraws the value; a full dropping
    /// queue rejects it; a full sliding queue drops its oldest item. A queue that has ended,
    /// failed, or shut down rejects it.
    ///
    /// The value moves into the queue, so the effect runs once; running it again dies.
    #[must_use = "this operation does nothing until run"]
    fn offer<E2, R>(&self, value: A) -> Effect<bool, E2, R>;

    /// Offers `value` synchronously, outside any effect and without waiting; returns whether
    /// the queue accepted it. A full suspending queue rejects it.
    #[must_use]
    fn offer_sync(&self, value: A) -> bool;

    /// Offers every value in order and succeeds with those the queue did not accept: none for a
    /// sliding or unbounded queue, the overflow for a dropping one, and the rest once the queue
    /// stops accepting. A suspending queue waits, interruptibly, until it has taken them all.
    ///
    /// The values move into the queue, so the effect runs once; running it again dies.
    #[must_use = "this operation does nothing until run"]
    fn offer_all<E2, R>(&self, values: impl IntoIterator<Item = A>) -> Effect<Vec<A>, E2, R>;

    /// Ends the queue gracefully: it accepts no new offers, and once its items are taken every
    /// take fails with [`QueueError::Done`](crate::QueueError::Done). Succeeds with whether the
    /// queue was open.
    #[must_use = "this operation does nothing until run"]
    fn end<E2, R>(&self) -> Effect<bool, E2, R>;

    /// Ends the queue synchronously, outside any effect; returns whether it was open.
    #[must_use]
    fn end_sync(&self) -> bool;

    /// Fails the queue with `error`: it accepts no new offers, and once its items are taken
    /// every take fails with [`QueueError::Error`](crate::QueueError::Error). Succeeds with
    /// whether the queue was open.
    #[must_use = "this operation does nothing until run"]
    fn fail<E2, R>(&self, error: E) -> Effect<bool, E2, R>;

    /// Fails the queue with `error` synchronously, outside any effect; returns whether it was
    /// open.
    #[must_use]
    fn fail_sync(&self, error: E) -> bool;

    /// Fails the queue with `cause`, whose typed failures each take sees as
    /// [`QueueError::Error`](crate::QueueError::Error). Succeeds with whether the queue was open.
    #[must_use = "this operation does nothing until run"]
    fn fail_cause<E2, R>(&self, cause: Cause<E>) -> Effect<bool, E2, R>;

    /// Fails the queue with `cause` synchronously, outside any effect; returns whether it was
    /// open.
    #[must_use]
    fn fail_cause_sync(&self, cause: Cause<E>) -> bool;

    /// Shuts the queue down at once: discards its items, rejects waiting offers, and makes every
    /// take fail — with the queue's failure if it was ending, otherwise with interruption.
    /// Succeeds with whether the queue was not already done.
    #[must_use = "this operation does nothing until run"]
    fn shutdown<E2, R>(&self) -> Effect<bool, E2, R>;
}

impl<A, E> Enqueue<A, E> for Queue<A, E>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
{
    fn offer<E2, R>(&self, value: A) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.offer(RawValue::owned(value)))
    }

    fn offer_sync(&self, value: A) -> bool {
        self.raw.offer_sync(RawValue::owned(value))
    }

    fn offer_all<E2, R>(&self, values: impl IntoIterator<Item = A>) -> Effect<Vec<A>, E2, R> {
        let values = values.into_iter().map(RawValue::owned);
        Effect::from_raw_unchecked(convert(self.raw.offer_all(values), items::<A>))
    }

    fn end<E2, R>(&self) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.fail_cause(done::<E>))
    }

    fn end_sync(&self) -> bool {
        self.raw.fail_cause_sync(done::<E>)
    }

    fn fail<E2, R>(&self, error: E) -> Effect<bool, E2, R> {
        self.fail_cause(Cause::fail(error))
    }

    fn fail_sync(&self, error: E) -> bool {
        self.fail_cause_sync(Cause::fail(error))
    }

    fn fail_cause<E2, R>(&self, cause: Cause<E>) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.fail_cause(failed(cause)))
    }

    fn fail_cause_sync(&self, cause: Cause<E>) -> bool {
        self.raw.fail_cause_sync(failed(cause))
    }

    fn shutdown<E2, R>(&self) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.shutdown())
    }
}
