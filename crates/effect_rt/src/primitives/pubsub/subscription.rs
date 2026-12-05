use std::fmt;
use std::sync::Arc;

use crate::cause::Cause;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::current_fiber_id;
use crate::primitives::pubsub::Inner;
use crate::primitives::pubsub::state::Ended;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::Value;

/// One subscriber's place in a [`PubSub`](crate::PubSub): receives every message published
/// after it subscribed.
///
/// Clones share the subscription; it ends when [`Subscription::unsubscribe_sync`] is called
/// or the last clone is dropped. Taking from an ended subscription, or from one whose pubsub
/// shut down, interrupts the taker.
#[derive(Clone)]
pub struct Subscription {
    membership: Arc<Membership>,
}

/// The registration a subscription holds; dropping it unsubscribes.
struct Membership {
    pubsub: Arc<Inner>,
    id: u64,
}

impl Membership {
    fn unsubscribe(&self) {
        self.pubsub.update(|state| state.unsubscribe(self.id));
    }
}

impl Drop for Membership {
    fn drop(&mut self) {
        self.unsubscribe();
    }
}

/// The exit of a take: what it took, or the interruption of the taker once the subscription
/// has ended.
fn taken<T: Send + 'static>(outcome: Result<T, Ended>) -> Exit {
    match outcome {
        Ok(taken) => Exit::Success(Value::owned(taken)),
        Err(Ended) => Exit::Failure(Cause::interrupt(current_fiber_id())),
    }
}

impl Subscription {
    pub(super) fn new(pubsub: Arc<Inner>, id: u64) -> Self {
        Self { membership: Arc::new(Membership { pubsub, id }) }
    }

    /// Waits, interruptibly, for the next message and succeeds with it
    /// (`Arc<dyn Any + Send + Sync>`).
    pub fn take(&self) -> Effect {
        claim(
            &self.membership,
            |member| &member.pubsub.readers,
            |member| member.pubsub.update(|state| state.take(member.id)).map(taken),
        )
    }

    /// Takes up to `max` messages without waiting (`Vec<Arc<dyn Any + Send + Sync>>`).
    pub fn take_up_to(&self, max: usize) -> Effect {
        self.take_between(0, max)
    }

    /// Waits, interruptibly, until at least `min` messages (at most the capacity) are unread,
    /// then takes up to `max` of them (`Vec<Arc<dyn Any + Send + Sync>>`).
    pub fn take_between(&self, min: usize, max: usize) -> Effect {
        claim(
            &self.membership,
            |member| &member.pubsub.readers,
            move |member| {
                member.pubsub.update(|state| state.take_between(member.id, min, max)).map(taken)
            },
        )
    }

    /// How many messages wait for this subscriber; `None` once the subscription has ended.
    #[must_use]
    pub fn remaining_sync(&self) -> Option<usize> {
        lock(&self.membership.pubsub.state).remaining(self.membership.id)
    }

    /// An effect succeeding with how many messages wait for this subscriber (`usize`); once the
    /// subscription has ended, it interrupts the caller.
    pub fn remaining(&self) -> Effect {
        let subscription = self.clone();
        Effect::from_fn(move || taken(subscription.remaining_sync().ok_or(Ended)))
    }

    /// Ends the subscription: its unread messages no longer hold room in the pubsub, and its
    /// waiting takers are interrupted.
    pub fn unsubscribe_sync(&self) {
        self.membership.unsubscribe();
    }

    /// [`Subscription::unsubscribe_sync`] as an effect.
    pub fn unsubscribe(&self) -> Effect {
        let subscription = self.clone();
        Effect::from_fn(move || {
            subscription.unsubscribe_sync();
            Exit::unit()
        })
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let remaining = lock(&self.membership.pubsub.state).remaining(self.membership.id);
        f.debug_struct("Subscription").field("remaining", &remaining).finish()
    }
}
