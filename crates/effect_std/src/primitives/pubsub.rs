use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{
    PubSub as RawPubSub, QueueStrategy, Subscription as RawSubscription, Value as RawValue,
};

use crate::effect::Effect;
use crate::primitives::raw::{convert, message, messages, sync};
use crate::scoped::ScopedEffect;

/// A broadcast channel: Effect's `PubSub`.
///
/// Every [`Subscription`] receives, in order, each message published after it subscribed. A
/// bounded pubsub keeps a message until every subscriber has taken it; when the slowest
/// subscriber falls `capacity` messages behind, a bounded pubsub makes publishers wait, a
/// dropping one rejects new messages, and a sliding one drops the oldest. Messages published
/// with no subscriber are discarded. Clones share the pubsub.
///
/// ```
/// use effect_std::{Effect, PubSub, ScopedEffect};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let program: Effect<Vec<&str>> = Effect::scoped(ScopedEffect::generator(|y| async move {
///     let pubsub = y.run(PubSub::bounded(8)).await;
///     let subscription = y.scoped(pubsub.subscribe()).await;
///     y.run(pubsub.publish_all(["a", "b"])).await;
///     Ok(y.run(subscription.take_all()).await)
/// }));
/// assert_eq!(program.run().await.ok(), Some(vec!["a", "b"]));
/// # });
/// ```
pub struct PubSub<A> {
    raw: RawPubSub,
    _marker: PhantomData<fn(A) -> A>,
}

impl<A> PubSub<A>
where
    A: Clone + Send + Sync + 'static,
{
    /// An effect that creates a pubsub that applies `strategy` while the slowest subscriber is
    /// `capacity` messages behind.
    pub fn make<E, R>(capacity: usize, strategy: QueueStrategy) -> Effect<Self, E, R> {
        sync(move || Self::new(capacity, strategy))
    }

    /// A pubsub that applies `strategy` while the slowest subscriber is `capacity` messages
    /// behind, created synchronously outside any effect.
    #[must_use]
    pub fn new(capacity: usize, strategy: QueueStrategy) -> Self {
        Self::from_raw(RawPubSub::new(Some(capacity), strategy))
    }

    /// An effect that creates a pubsub whose publishers wait while the slowest subscriber is
    /// `capacity` messages behind.
    pub fn bounded<E, R>(capacity: usize) -> Effect<Self, E, R> {
        Self::make(capacity, QueueStrategy::Suspend)
    }

    /// An effect that creates a pubsub without a capacity; publishers never wait.
    pub fn unbounded<E, R>() -> Effect<Self, E, R> {
        sync(|| Self::from_raw(RawPubSub::new(None, QueueStrategy::Suspend)))
    }

    /// An effect that creates a pubsub that rejects messages while the slowest subscriber is
    /// `capacity` messages behind.
    pub fn dropping<E, R>(capacity: usize) -> Effect<Self, E, R> {
        Self::make(capacity, QueueStrategy::Dropping)
    }

    /// An effect that creates a pubsub that drops its oldest message to accept a new one while
    /// the slowest subscriber is `capacity` messages behind.
    pub fn sliding<E, R>(capacity: usize) -> Effect<Self, E, R> {
        Self::make(capacity, QueueStrategy::Sliding)
    }

    /// The most unread messages the pubsub keeps; `None` when unbounded.
    #[must_use]
    pub fn capacity(&self) -> Option<usize> {
        self.raw.capacity()
    }

    /// Succeeds with how many messages some subscriber has not yet taken; `0` once shut down.
    pub fn len<E, R>(&self) -> Effect<usize, E, R> {
        let raw = self.raw.clone();
        sync(move || raw.len_sync())
    }

    /// Succeeds with whether every subscriber has taken every message.
    pub fn is_empty<E, R>(&self) -> Effect<bool, E, R> {
        let raw = self.raw.clone();
        sync(move || raw.len_sync() == 0)
    }

    /// Publishes `value` and succeeds with whether it was published. A full bounded pubsub
    /// waits, interruptibly, for room; shutting it down meanwhile interrupts the publisher.
    pub fn publish<E, R>(&self, value: A) -> Effect<bool, E, R> {
        Effect::from_raw_unchecked(self.raw.publish(Arc::new(value)))
    }

    /// Publishes `value` synchronously, outside any effect and without waiting; returns
    /// whether it was published.
    #[must_use]
    pub fn publish_sync(&self, value: A) -> bool {
        self.raw.publish_sync(Arc::new(value))
    }

    /// Publishes every value in order and succeeds with whether all were published; a bounded
    /// pubsub waits, interruptibly, for room for each.
    pub fn publish_all<E, R>(&self, values: impl IntoIterator<Item = A>) -> Effect<bool, E, R> {
        let messages =
            values.into_iter().map(|value| Arc::new(value) as Arc<dyn Any + Send + Sync>);
        Effect::from_raw_unchecked(self.raw.publish_all(messages))
    }

    /// Subscribes in the current scope, succeeding with a [`Subscription`] that receives every
    /// message published from now on, until the scope closes or it is unsubscribed.
    pub fn subscribe<E: Send + Sync + 'static, R: 'static>(
        &self,
    ) -> ScopedEffect<Subscription<A>, E, R> {
        let subscribing = Effect::from_raw_unchecked(convert(self.raw.subscribe(), |raw| {
            RawValue::owned(Subscription::<A> { raw, _marker: PhantomData })
        }));
        Effect::acquire_release(subscribing, |subscription: Subscription<A>, _| {
            subscription.unsubscribe::<std::convert::Infallible, R>()
        })
    }

    /// Shuts the pubsub down: discards unread messages, ends every subscription, interrupts
    /// waiting publishers, and rejects later publishes.
    pub fn shutdown<E, R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.shutdown())
    }

    /// Waits, interruptibly, until the pubsub shuts down.
    pub fn await_shutdown<E, R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.await_shutdown())
    }
}

impl<A> PubSub<A> {
    fn from_raw(raw: RawPubSub) -> Self {
        Self { raw, _marker: PhantomData }
    }
}

impl<A> Clone for PubSub<A> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A> fmt::Debug for PubSub<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PubSub").field(&self.raw).finish()
    }
}

/// One subscriber's view of a [`PubSub`]: the messages published since it subscribed.
///
/// Taking from a subscription that has ended, or whose pubsub shut down, interrupts the taker.
/// Clones share the subscription, which ends when the scope it was made in closes or it is
/// unsubscribed.
pub struct Subscription<A> {
    raw: RawSubscription,
    _marker: PhantomData<fn() -> A>,
}

impl<A> Subscription<A>
where
    A: Clone + Send + Sync + 'static,
{
    /// Waits, interruptibly, for the next message and succeeds with it.
    pub fn take<E, R>(&self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(convert(self.raw.take(), |taken: Arc<dyn Any + Send + Sync>| {
            message::<A>(taken).map_or_else(RawValue::owned, RawValue::owned)
        }))
    }

    /// Waits, interruptibly, for at least one message and succeeds with every unread one.
    pub fn take_all<E, R>(&self) -> Effect<Vec<A>, E, R> {
        self.take_between(1, usize::MAX)
    }

    /// Succeeds with up to `max` unread messages, without waiting.
    pub fn take_up_to<E, R>(&self, max: usize) -> Effect<Vec<A>, E, R> {
        Effect::from_raw_unchecked(convert(self.raw.take_up_to(max), messages::<A>))
    }

    /// Waits, interruptibly, until at least `min` messages (at most the capacity) are unread,
    /// then succeeds with up to `max` of them.
    pub fn take_between<E, R>(&self, min: usize, max: usize) -> Effect<Vec<A>, E, R> {
        Effect::from_raw_unchecked(convert(self.raw.take_between(min, max), messages::<A>))
    }

    /// Succeeds with how many messages wait for this subscriber; interrupts the caller once the
    /// subscription has ended.
    pub fn remaining<E, R>(&self) -> Effect<usize, E, R> {
        Effect::from_raw_unchecked(self.raw.remaining())
    }

    /// Ends the subscription: its unread messages no longer hold room in the pubsub, and its
    /// waiting takers are interrupted.
    pub fn unsubscribe<E, R>(&self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.unsubscribe())
    }
}

impl<A> Clone for Subscription<A> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A> fmt::Debug for Subscription<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Subscription").field(&self.raw).finish()
    }
}
