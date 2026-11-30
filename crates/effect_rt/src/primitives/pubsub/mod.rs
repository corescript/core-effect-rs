mod state;
mod subscription;

use std::any::Any;
use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::cause::RawCause;
use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::queue::QueueStrategy;
use crate::primitives::wait::{claim, or_wait, wait};
use crate::sync::lock;
use crate::value::RawValue;

use state::{Published, State};
pub use subscription::RawSubscription;

/// A published message, shared by every subscriber that receives it.
pub(crate) type Message = Arc<dyn Any + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    /// Woken when messages arrive, subscriptions end, or the pubsub shuts down.
    readers: Notify,
    /// Woken when room frees up or the pubsub shuts down.
    writers: Notify,
}

impl Inner {
    /// Runs `change` under the lock, then wakes the waiters it concerns and drops the messages
    /// it discarded.
    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let (result, fallout) = {
            let mut state = lock(&self.state);
            let result = change(&mut state);
            (result, state.take_fallout())
        };
        if fallout.readers {
            self.readers.notify_waiters();
        }
        if fallout.writers {
            self.writers.notify_waiters();
        }
        result
    }

    /// Publishes `message`; `None` when a suspending pubsub has no room.
    fn publish(&self, message: &Message, interrupt_on_shutdown: bool) -> Option<RawExit> {
        match self.update(|state| state.publish(message)) {
            Published::Accepted => Some(verdict(true)),
            Published::Rejected => Some(verdict(false)),
            Published::Full => None,
            Published::Shutdown(by) if interrupt_on_shutdown => {
                Some(RawExit::Failure(RawCause::interrupt(by)))
            }
            Published::Shutdown(_) => Some(verdict(false)),
        }
    }
}

fn verdict(published: bool) -> RawExit {
    RawExit::Success(RawValue::owned(published))
}

/// Waits, interruptibly, for room to publish `message`; a shutdown meanwhile interrupts.
fn wait_to_publish(inner: &Arc<Inner>, message: Message) -> RawEffect {
    let attempt = Arc::new(move |inner: &Inner| inner.publish(&message, true));
    wait(Arc::clone(inner), |inner| &inner.writers, attempt)
}

/// A broadcast channel: Effect's `PubSub`, erased.
///
/// Every subscriber receives each message published after it subscribed, in order. Messages
/// are `Arc<dyn Any + Send + Sync>`, shared between subscribers. A bounded pubsub keeps a
/// message until every subscriber has taken it and applies its [`QueueStrategy`] when the
/// slowest subscriber falls `capacity` messages behind; with no subscribers, published messages
/// are discarded. Waiting publishers and subscribers are interruptible and leave nothing behind.
///
/// ```
/// use std::sync::Arc;
/// use effect_rt::{QueueStrategy, RawContext, RawExit, RawPubSub, RawSubscription};
///
/// let pubsub = RawPubSub::new(Some(4), QueueStrategy::Suspend);
/// let RawExit::Success(subscription) = effect_rt::run_sync(pubsub.subscribe(), RawContext::empty())
/// else { unreachable!() };
/// let subscription = subscription.take::<RawSubscription>().unwrap();
/// assert!(pubsub.publish_unsafe(Arc::new(5_u8)));
/// assert_eq!(subscription.remaining_unsafe(), Some(1));
/// ```
#[derive(Clone)]
pub struct RawPubSub {
    inner: Arc<Inner>,
}

impl RawPubSub {
    /// A pubsub keeping at most `capacity` unread messages, or any number when `None`.
    #[must_use]
    pub fn new(capacity: Option<usize>, strategy: QueueStrategy) -> Self {
        let state = Mutex::new(State::new(capacity, strategy));
        Self { inner: Arc::new(Inner { state, readers: Notify::new(), writers: Notify::new() }) }
    }

    /// The most unread messages the pubsub keeps; `None` when unbounded.
    #[must_use]
    pub fn capacity(&self) -> Option<usize> {
        lock(&self.inner.state).capacity()
    }

    /// How many messages some subscriber has not yet taken; `0` once shut down.
    #[must_use]
    pub fn size_unsafe(&self) -> usize {
        lock(&self.inner.state).size()
    }

    /// Whether the pubsub has shut down.
    #[must_use]
    pub fn is_shutdown_unsafe(&self) -> bool {
        lock(&self.inner.state).is_shutdown()
    }

    /// Publishes `message` without waiting; returns whether it was published. A full
    /// suspending or dropping pubsub, and one that has shut down, reject it.
    pub fn publish_unsafe(&self, message: Arc<dyn Any + Send + Sync>) -> bool {
        matches!(self.inner.update(|state| state.publish(&message)), Published::Accepted)
    }

    /// An effect that publishes `message` and succeeds with whether it did (`bool`). A full
    /// suspending pubsub waits, interruptibly, for room; shutting it down meanwhile interrupts
    /// the publisher.
    #[must_use]
    pub fn publish(&self, message: Arc<dyn Any + Send + Sync>) -> RawEffect {
        let (inner, waiting) = (Arc::clone(&self.inner), Arc::clone(&self.inner));
        let attempting = Arc::clone(&message);
        or_wait(
            move || inner.publish(&attempting, false),
            move || wait_to_publish(&waiting, Arc::clone(&message)),
        )
    }

    /// An effect that publishes every message in order and succeeds with whether all were
    /// published (`bool`); a suspending pubsub waits, interruptibly, for room for each.
    #[must_use]
    pub fn publish_all(&self, messages: Vec<Arc<dyn Any + Send + Sync>>) -> RawEffect {
        let inner = Arc::clone(&self.inner);
        RawEffect::generator(move |slot| {
            let (inner, messages) = (Arc::clone(&inner), messages.clone());
            async move {
                let mut all = true;
                for message in messages {
                    let published = match inner.publish(&message, false) {
                        Some(exit) => exit,
                        None => {
                            let waited = wait_to_publish(&inner, message);
                            RawExit::Success(slot.yield_effect(waited).await)
                        }
                    };
                    all &= matches!(published, RawExit::Success(value)
                        if value.downcast_ref::<bool>() == Some(&true));
                }
                verdict(all)
            }
        })
    }

    /// An effect that subscribes and succeeds with the [`RawSubscription`], which receives every
    /// message published from now on until it is unsubscribed or dropped.
    #[must_use]
    pub fn subscribe(&self) -> RawEffect {
        let inner = Arc::clone(&self.inner);
        RawEffect::from_fn(move || {
            let id = inner.update(State::subscribe);
            RawExit::Success(RawValue::owned(RawSubscription::new(Arc::clone(&inner), id)))
        })
    }

    /// An effect that shuts the pubsub down: it discards unread messages, ends every
    /// subscription, interrupts waiting publishers, and rejects later publishes.
    #[must_use]
    pub fn shutdown(&self) -> RawEffect {
        let inner = Arc::clone(&self.inner);
        RawEffect::with_fiber(move |fiber| {
            let by = Some(fiber.id());
            inner.update(|state| state.shutdown(by));
            RawEffect::unit()
        })
    }

    /// Waits, interruptibly, until the pubsub shuts down.
    #[must_use]
    pub fn await_shutdown(&self) -> RawEffect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            |inner| lock(&inner.state).is_shutdown().then(RawExit::unit),
        )
    }
}

impl fmt::Debug for RawPubSub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("RawPubSub")
            .field("capacity", &state.capacity())
            .field("size", &state.size())
            .finish_non_exhaustive()
    }
}
