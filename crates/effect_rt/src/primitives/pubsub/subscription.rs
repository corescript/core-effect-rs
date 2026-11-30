use std::fmt;
use std::sync::Arc;

use crate::cause::RawCause;
use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::fiber::current_fiber_id;
use crate::primitives::pubsub::Inner;
use crate::primitives::pubsub::state::Ended;
use crate::primitives::wait::claim;
use crate::sync::lock;
use crate::value::RawValue;

/// One subscriber's place in a [`RawPubSub`](crate::RawPubSub): receives every message published
/// after it subscribed.
///
/// Clones share the subscription; it ends when [`RawSubscription::unsubscribe_unsafe`] is called
/// or the last clone is dropped. Taking from an ended subscription, or from one whose pubsub
/// shut down, interrupts the taker.
#[derive(Clone)]
pub struct RawSubscription {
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
fn taken<T: Send + 'static>(outcome: Result<T, Ended>) -> RawExit {
    match outcome {
        Ok(taken) => RawExit::Success(RawValue::owned(taken)),
        Err(Ended) => RawExit::Failure(RawCause::interrupt(current_fiber_id())),
    }
}

impl RawSubscription {
    pub(super) fn new(pubsub: Arc<Inner>, id: u64) -> Self {
        Self { membership: Arc::new(Membership { pubsub, id }) }
    }

    /// Waits, interruptibly, for the next message and succeeds with it
    /// (`Arc<dyn Any + Send + Sync>`).
    #[must_use]
    pub fn take(&self) -> RawEffect {
        claim(
            &self.membership,
            |member| &member.pubsub.readers,
            |member| member.pubsub.update(|state| state.take(member.id)).map(taken),
        )
    }

    /// Takes up to `max` messages without waiting (`Vec<Arc<dyn Any + Send + Sync>>`).
    #[must_use]
    pub fn take_up_to(&self, max: usize) -> RawEffect {
        self.take_between(0, max)
    }

    /// Waits, interruptibly, until at least `min` messages (at most the capacity) are unread,
    /// then takes up to `max` of them (`Vec<Arc<dyn Any + Send + Sync>>`).
    #[must_use]
    pub fn take_between(&self, min: usize, max: usize) -> RawEffect {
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
    pub fn remaining_unsafe(&self) -> Option<usize> {
        lock(&self.membership.pubsub.state).remaining(self.membership.id)
    }

    /// An effect succeeding with how many messages wait for this subscriber (`usize`); once the
    /// subscription has ended, it interrupts the caller.
    #[must_use]
    pub fn remaining(&self) -> RawEffect {
        let subscription = self.clone();
        RawEffect::from_fn(move || taken(subscription.remaining_unsafe().ok_or(Ended)))
    }

    /// Ends the subscription: its unread messages no longer hold room in the pubsub, and its
    /// waiting takers are interrupted.
    pub fn unsubscribe_unsafe(&self) {
        self.membership.unsubscribe();
    }

    /// [`RawSubscription::unsubscribe_unsafe`] as an effect.
    #[must_use]
    pub fn unsubscribe(&self) -> RawEffect {
        let subscription = self.clone();
        RawEffect::from_fn(move || {
            subscription.unsubscribe_unsafe();
            RawExit::unit()
        })
    }
}

impl fmt::Debug for RawSubscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let remaining = lock(&self.membership.pubsub.state).remaining(self.membership.id);
        f.debug_struct("RawSubscription").field("remaining", &remaining).finish()
    }
}
