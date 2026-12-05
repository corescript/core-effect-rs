mod state;
mod subscription;

use std::any::Any;
use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::cause::Cause;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::current_fiber_id;
use crate::fiber_id::FiberId;
use crate::primitives::queue::QueueStrategy;
use crate::primitives::wait::{claim, or_wait, wait};
use crate::sync::lock;
use crate::value::Value;

use state::{Published, State};
pub use subscription::Subscription;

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
    fn publish(&self, message: &Message, interrupt_on_shutdown: bool) -> Option<Exit> {
        match self.update(|state| state.publish(message)) {
            Published::Accepted => Some(verdict(true)),
            Published::Rejected => Some(verdict(false)),
            Published::Full => None,
            Published::Shutdown(by) if interrupt_on_shutdown => {
                Some(Exit::Failure(Cause::interrupt(by)))
            }
            Published::Shutdown(_) => Some(verdict(false)),
        }
    }
}

fn verdict(published: bool) -> Exit {
    Exit::Success(Value::owned(published))
}

/// Waits, interruptibly, for room to publish `message`; a shutdown meanwhile interrupts.
fn wait_to_publish(inner: &Arc<Inner>, message: Message) -> Effect {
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
/// use effect_rt::{QueueStrategy, Context, Exit, PubSub, Subscription};
///
/// let pubsub = PubSub::new(Some(4), QueueStrategy::Suspend);
/// let Exit::Success(subscription) = effect_rt::run_sync(pubsub.subscribe(), Context::empty())
/// else { unreachable!() };
/// let subscription = subscription.take::<Subscription>().unwrap();
/// assert!(pubsub.publish_sync(Arc::new(5_u8)));
/// assert_eq!(subscription.remaining_sync(), Some(1));
/// ```
#[derive(Clone)]
pub struct PubSub {
    inner: Arc<Inner>,
}

impl PubSub {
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
    pub fn len_sync(&self) -> usize {
        lock(&self.inner.state).size()
    }

    /// Whether the pubsub has shut down.
    #[must_use]
    pub fn is_shutdown(&self) -> bool {
        lock(&self.inner.state).is_shutdown()
    }

    /// Publishes `message` without waiting; returns whether it was published. A full
    /// suspending or dropping pubsub, and one that has shut down, reject it.
    pub fn publish_sync(&self, message: Arc<dyn Any + Send + Sync>) -> bool {
        matches!(self.inner.update(|state| state.publish(&message)), Published::Accepted)
    }

    /// An effect that publishes `message` and succeeds with whether it did (`bool`). A full
    /// suspending pubsub waits, interruptibly, for room; shutting it down meanwhile interrupts
    /// the publisher.
    pub fn publish(&self, message: Arc<dyn Any + Send + Sync>) -> Effect {
        let (inner, waiting) = (Arc::clone(&self.inner), Arc::clone(&self.inner));
        let attempting = Arc::clone(&message);
        or_wait(
            move || inner.publish(&attempting, false),
            move || wait_to_publish(&waiting, Arc::clone(&message)),
        )
    }

    /// An effect that publishes every message in order and succeeds with whether all were
    /// published (`bool`); a suspending pubsub waits, interruptibly, for room for each.
    pub fn publish_all(
        &self,
        messages: impl IntoIterator<Item = Arc<dyn Any + Send + Sync>>,
    ) -> Effect {
        let messages: Vec<Arc<dyn Any + Send + Sync>> = messages.into_iter().collect();
        let inner = Arc::clone(&self.inner);
        Effect::generator(move |slot| {
            let (inner, messages) = (Arc::clone(&inner), messages.clone());
            async move {
                let mut all = true;
                for message in messages {
                    let published = match inner.publish(&message, false) {
                        Some(exit) => exit,
                        None => {
                            let waited = wait_to_publish(&inner, message);
                            Exit::Success(slot.yield_effect(waited).await)
                        }
                    };
                    all &= matches!(published, Exit::Success(value)
                        if value.downcast_ref::<bool>() == Some(&true));
                }
                verdict(all)
            }
        })
    }

    /// An effect that subscribes and succeeds with the [`Subscription`], which receives every
    /// message published from now on until it is unsubscribed or dropped.
    pub fn subscribe(&self) -> Effect {
        let inner = Arc::clone(&self.inner);
        Effect::from_fn(move || {
            let id = inner.update(State::subscribe);
            Exit::Success(Value::owned(Subscription::new(Arc::clone(&inner), id)))
        })
    }

    /// Shuts the pubsub down without waiting: it discards unread messages, ends every
    /// subscription, interrupts waiting publishers on behalf of the running fiber, if any, and
    /// rejects later publishes.
    pub fn shutdown_sync(&self) {
        self.shut_down(current_fiber_id());
    }

    /// [`PubSub::shutdown_sync`] as an effect, interrupting waiting publishers on behalf of the
    /// fiber that runs it.
    pub fn shutdown(&self) -> Effect {
        let pubsub = self.clone();
        Effect::with_fiber(move |fiber| {
            pubsub.shut_down(Some(fiber.id()));
            Effect::unit()
        })
    }

    fn shut_down(&self, by: Option<FiberId>) {
        self.inner.update(|state| state.shutdown(by));
    }

    /// Waits, interruptibly, until the pubsub shuts down.
    pub fn await_shutdown(&self) -> Effect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            |inner| lock(&inner.state).is_shutdown().then(Exit::unit),
        )
    }
}

impl fmt::Debug for PubSub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("PubSub")
            .field("capacity", &state.capacity())
            .field("len", &state.size())
            .finish_non_exhaustive()
    }
}
