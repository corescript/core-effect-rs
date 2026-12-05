mod offer;
mod state;

use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::cause::Cause;
use crate::defect::Defect;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::wait::{Slot, claim, or_wait};
use crate::sync::lock;
use crate::value::Value;

use state::{Offered, State};

/// What a bounded queue or pubsub does with an item offered while it is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QueueStrategy {
    /// Backpressure: the offer waits until there is room.
    #[default]
    Suspend,
    /// The incoming item is dropped and the offer reports `false`.
    Dropping,
    /// The oldest buffered item is dropped to make room.
    Sliding,
}

/// Builds, for each fiber that observes it, the cause a terminated queue fails with.
pub(crate) type CauseFn = Arc<dyn Fn() -> Cause + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    /// Woken when items arrive or the queue terminates: takers, peekers, and awaiters wait here.
    readers: Notify,
    /// Woken when suspended offers are admitted or rejected.
    writers: Notify,
}

impl Inner {
    /// Runs `change` under the lock, then wakes the waiters it concerns and drops the items it
    /// discarded.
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
}

/// The exit of a take: the item, or the termination cause built for this taker.
fn taken(outcome: Result<Value, CauseFn>) -> Exit {
    outcome.map_or_else(|cause| Exit::Failure(cause()), Exit::Success)
}

/// The exit of a batch take: the items, or the termination cause built for this taker.
fn taken_all(outcome: Result<Vec<Value>, CauseFn>) -> Exit {
    taken(outcome.map(Value::owned))
}

fn verdict(accepted: bool) -> Exit {
    Exit::Success(Value::owned(accepted))
}

fn ran_twice() -> Exit {
    Exit::die(Defect::new("a queue offer ran again after its items moved into the queue"))
}

/// An asynchronous queue with typed termination: Effect 4's unified `Queue`, erased.
///
/// Items are [`Value`]s moved in by offers and out by takes. A bounded queue applies its
/// [`QueueStrategy`] when full. Terminating the queue ([`Queue::fail_cause_sync`]) stops
/// new offers while takers drain the buffered items and the offers already suspended; once
/// drained, every take fails with the termination cause. [`Queue::shutdown_sync`] discards
/// everything at once.
///
/// Every wait — a suspended offer, a take, a peek — is interruptible. A taker takes an item only
/// in the step it proceeds, and an interrupted suspended offer withdraws its item, so
/// interruption never loses a buffered item or leaves a waiter behind.
///
/// ```
/// use effect_rt::{QueueStrategy, Context, Queue, Value};
///
/// let queue = Queue::new(Some(2), QueueStrategy::Suspend);
/// assert!(queue.offer_sync(Value::owned(1_u8)));
/// let exit = effect_rt::run_sync(queue.take(), Context::empty());
/// assert!(matches!(exit, effect_rt::Exit::Success(v) if v.downcast_ref::<u8>() == Some(&1)));
/// ```
#[derive(Clone)]
pub struct Queue {
    inner: Arc<Inner>,
}

impl Queue {
    /// An empty, open queue holding at most `capacity` items, or any number when `None`.
    #[must_use]
    pub fn new(capacity: Option<usize>, strategy: QueueStrategy) -> Self {
        let state = Mutex::new(State::new(capacity, strategy));
        Self { inner: Arc::new(Inner { state, readers: Notify::new(), writers: Notify::new() }) }
    }

    /// The most items the queue buffers; `None` when unbounded.
    #[must_use]
    pub fn capacity(&self) -> Option<usize> {
        lock(&self.inner.state).capacity()
    }

    /// The strategy the queue applies when full.
    #[must_use]
    pub fn strategy(&self) -> QueueStrategy {
        lock(&self.inner.state).strategy()
    }

    /// How many items are buffered now; `0` once the queue is done.
    #[must_use]
    pub fn len_sync(&self) -> usize {
        lock(&self.inner.state).size()
    }

    /// Offers `item` without waiting: buffers it if there is room or the strategy makes room,
    /// and returns whether it did. A full suspending queue, and a queue no longer open, reject
    /// it.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn offer_sync(&self, item: Value) -> bool {
        matches!(self.inner.update(|state| state.offer(item)), Offered::Accepted)
    }

    /// An effect that offers `item` and succeeds with whether the queue accepted it (`bool`).
    /// On a full suspending queue it waits, interruptibly, for room; interruption withdraws the
    /// item. The item moves into the queue, so the effect runs once; a second run dies.
    pub fn offer(&self, item: Value) -> Effect {
        let (slot, inner) = (Arc::new(Slot::new(item)), Arc::clone(&self.inner));
        let (attempting, waiting) = (Arc::clone(&slot), Arc::clone(&self.inner));
        or_wait(
            move || {
                let Some(item) = attempting.take() else { return Some(ran_twice()) };
                match inner.update(|state| state.offer(item)) {
                    Offered::Accepted => Some(verdict(true)),
                    Offered::Rejected(_) => Some(verdict(false)),
                    Offered::Full(item) => {
                        attempting.put(item);
                        None
                    }
                }
            },
            move || {
                offer::suspend(&waiting, slot.take().map(|item| vec![item]), |rejected| {
                    verdict(rejected.is_empty())
                })
            },
        )
    }

    /// An effect that offers every item in order and succeeds with those the queue did not
    /// accept (`Vec<Value>`): none for a sliding or unbounded queue, the overflow for a
    /// dropping one, and the rest once the queue stops accepting. A suspending queue buffers
    /// what fits and waits, interruptibly, until it has taken the rest; interruption withdraws
    /// what it has not taken. The effect runs once; a second run dies.
    pub fn offer_all(&self, items: impl IntoIterator<Item = Value>) -> Effect {
        let items: Vec<Value> = items.into_iter().collect();
        let (slot, inner) = (Arc::new(Slot::new(items)), Arc::clone(&self.inner));
        let (attempting, waiting) = (Arc::clone(&slot), Arc::clone(&self.inner));
        or_wait(
            move || {
                let Some(items) = attempting.take() else { return Some(ran_twice()) };
                let offered = inner.update(|state| state.offer_all(items));
                if offered.waiting.is_empty() {
                    return Some(Exit::Success(Value::owned(offered.rejected)));
                }
                // A suspending open queue rejects nothing, so only the waiting items remain.
                attempting.put(offered.waiting);
                None
            },
            move || {
                offer::suspend(&waiting, slot.take(), |rejected| {
                    Exit::Success(Value::owned(rejected))
                })
            },
        )
    }

    /// Terminates an open queue: it accepts no new offers, and once takers have drained its
    /// items and suspended offers, every take fails with the cause `cause` builds, anew for each
    /// taker. Returns whether the queue was open.
    pub fn fail_cause_sync(&self, cause: impl Fn() -> Cause + Send + Sync + 'static) -> bool {
        let cause: CauseFn = Arc::new(cause);
        self.inner.update(|state| state.fail(cause))
    }

    /// [`Queue::fail_cause_sync`] as an effect succeeding with its `bool`.
    pub fn fail_cause(&self, cause: impl Fn() -> Cause + Send + Sync + 'static) -> Effect {
        let (queue, cause): (Self, CauseFn) = (self.clone(), Arc::new(cause));
        Effect::from_fn(move || {
            let cause = Arc::clone(&cause);
            verdict(queue.inner.update(|state| state.fail(cause)))
        })
    }

    /// Ends the queue at once: discards its items, rejects suspended offers, and makes every
    /// take fail — with the termination cause if the queue was terminating, otherwise with
    /// interruption. Returns whether the queue was not already done.
    pub fn shutdown_sync(&self) -> bool {
        self.inner.update(State::shutdown)
    }

    /// [`Queue::shutdown_sync`] as an effect succeeding with its `bool`.
    pub fn shutdown(&self) -> Effect {
        let queue = self.clone();
        Effect::from_fn(move || verdict(queue.shutdown_sync()))
    }

    /// Waits, interruptibly, for an item and succeeds with it; once the queue is done, fails
    /// with its termination cause.
    pub fn take(&self) -> Effect {
        claim(&self.inner, |inner| &inner.readers, |inner| inner.update(State::take).map(taken))
    }

    /// Waits, interruptibly, until at least `min` items are buffered (at most the capacity),
    /// then succeeds with up to `max` of them (`Vec<Value>`). A terminating queue yields what
    /// is left without waiting for `min`; once done, it fails with its termination cause. A
    /// `min` of `0` takes what is buffered without waiting.
    pub fn take_between(&self, min: usize, max: usize) -> Effect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            move |inner| inner.update(|state| state.take_between(min, max)).map(taken_all),
        )
    }

    /// Takes an item if one is buffered, without waiting.
    #[must_use]
    pub fn poll(&self) -> Option<Value> {
        self.inner.update(State::poll)
    }

    /// Waits, interruptibly, for an item and ends with the exit `inspect` builds from it,
    /// leaving it in the queue; once the queue is done, fails with its termination cause.
    /// `inspect` runs while the queue is locked, so it must not use the queue.
    pub fn peek(&self, inspect: impl Fn(&Value) -> Exit + Send + Sync + 'static) -> Effect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            move |inner| {
                let peeked = match lock(&inner.state).peek()? {
                    Ok(item) => Ok(inspect(item)),
                    Err(cause) => Err(cause),
                };
                Some(peeked.unwrap_or_else(|cause| Exit::Failure(cause())))
            },
        )
    }

    /// Takes every buffered item without waiting (`Vec<Value>`), admitting suspended offers
    /// into the room it makes.
    pub fn clear(&self) -> Effect {
        let queue = self.clone();
        Effect::from_fn(move || Exit::Success(Value::owned(queue.inner.update(State::clear))))
    }

    /// Waits, interruptibly, until the queue is done: drained after termination, or shut down.
    pub fn await_done(&self) -> Effect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            |inner| lock(&inner.state).is_done().then(Exit::unit),
        )
    }
}

impl fmt::Debug for Queue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("Queue")
            .field("capacity", &state.capacity())
            .field("strategy", &state.strategy())
            .field("len", &state.size())
            .finish_non_exhaustive()
    }
}
