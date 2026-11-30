use effect_rt::{RawCause, RawFailure, RawValue};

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
    fn offer<E2, R>(&self, value: A) -> Effect<bool, E2, R>;

    /// Offers `value` outside any effect, without waiting; returns whether the queue accepted
    /// it. A full suspending queue rejects it.
    fn offer_unsafe(&self, value: A) -> bool;

    /// Offers every value in order and succeeds with those the queue did not accept: none for a
    /// sliding or unbounded queue, the overflow for a dropping one, and the rest once the queue
    /// stops accepting. A suspending queue waits, interruptibly, until it has taken them all.
    ///
    /// The values move into the queue, so the effect runs once; running it again dies.
    fn offer_all<E2, R>(&self, values: impl IntoIterator<Item = A>) -> Effect<Vec<A>, E2, R>;

    /// Ends the queue gracefully: it accepts no new offers, and once its items are taken every
    /// take fails with [`QueueError::Done`](crate::QueueError::Done). Succeeds with whether the
    /// queue was open.
    fn end<E2, R>(&self) -> Effect<bool, E2, R>;

    /// Ends the queue outside any effect; returns whether it was open.
    fn end_unsafe(&self) -> bool;

    /// Fails the queue with `error`: it accepts no new offers, and once its items are taken
    /// every take fails with [`QueueError::Error`](crate::QueueError::Error). Succeeds with
    /// whether the queue was open.
    fn fail<E2, R>(&self, error: E) -> Effect<bool, E2, R>;

    /// Fails the queue with `cause`, whose typed failures each take sees as
    /// [`QueueError::Error`](crate::QueueError::Error). Succeeds with whether the queue was open.
    fn fail_cause<E2, R>(&self, cause: Cause<E>) -> Effect<bool, E2, R>;

    /// Fails the queue with `cause` outside any effect; returns whether it was open.
    fn fail_cause_unsafe(&self, cause: Cause<E>) -> bool;

    /// Shuts the queue down at once: discards its items, rejects waiting offers, and makes every
    /// take fail — with the queue's failure if it was ending, otherwise with interruption.
    /// Succeeds with whether the queue was not already done.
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

    fn offer_unsafe(&self, value: A) -> bool {
        self.raw.offer_unsafe(RawValue::owned(value))
    }

    fn offer_all<E2, R>(&self, values: impl IntoIterator<Item = A>) -> Effect<Vec<A>, E2, R> {
        let values = values.into_iter().map(RawValue::owned).collect();
        Effect::from_raw_unchecked(convert(self.raw.offer_all(values), items::<A>))
    }

    fn end<E2, R>(&self) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.fail_cause(done::<E>))
    }

    fn end_unsafe(&self) -> bool {
        self.raw.fail_cause_unsafe(done::<E>)
    }

    fn fail<E2, R>(&self, error: E) -> Effect<bool, E2, R> {
        self.fail_cause(Cause::fail(error))
    }

    fn fail_cause<E2, R>(&self, cause: Cause<E>) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.fail_cause(failed(cause)))
    }

    fn fail_cause_unsafe(&self, cause: Cause<E>) -> bool {
        self.raw.fail_cause_unsafe(failed(cause))
    }

    fn shutdown<E2, R>(&self) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.shutdown())
    }
}
