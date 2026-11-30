mod offer;
mod state;

use std::fmt;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::cause::RawCause;
use crate::defect::Defect;
use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::wait::{Slot, claim, or_wait};
use crate::sync::lock;
use crate::value::RawValue;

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
pub(crate) type CauseFn = Arc<dyn Fn() -> RawCause + Send + Sync>;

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
fn taken(outcome: Result<RawValue, CauseFn>) -> RawExit {
    outcome.map_or_else(|cause| RawExit::Failure(cause()), RawExit::Success)
}

/// The exit of a batch take: the items, or the termination cause built for this taker.
fn taken_all(outcome: Result<Vec<RawValue>, CauseFn>) -> RawExit {
    taken(outcome.map(RawValue::owned))
}

fn verdict(accepted: bool) -> RawExit {
    RawExit::Success(RawValue::owned(accepted))
}

fn ran_twice() -> RawExit {
    RawExit::die(Defect::new("a queue offer ran again after its items moved into the queue"))
}

/// An asynchronous queue with typed termination: Effect 4's unified `Queue`, erased.
///
/// Items are [`RawValue`]s moved in by offers and out by takes. A bounded queue applies its
/// [`QueueStrategy`] when full. Terminating the queue ([`RawQueue::fail_cause_unsafe`]) stops
/// new offers while takers drain the buffered items and the offers already suspended; once
/// drained, every take fails with the termination cause. [`RawQueue::shutdown_unsafe`] discards
/// everything at once.
///
/// Every wait — a suspended offer, a take, a peek — is interruptible. A taker takes an item only
/// in the step it proceeds, and an interrupted suspended offer withdraws its item, so
/// interruption never loses a buffered item or leaves a waiter behind.
///
/// ```
/// use effect_rt::{QueueStrategy, RawContext, RawQueue, RawValue};
///
/// let queue = RawQueue::new(Some(2), QueueStrategy::Suspend);
/// assert!(queue.offer_unsafe(RawValue::owned(1_u8)));
/// let exit = effect_rt::run_sync(queue.take(), RawContext::empty());
/// assert!(matches!(exit, effect_rt::RawExit::Success(v) if v.downcast_ref::<u8>() == Some(&1)));
/// ```
#[derive(Clone)]
pub struct RawQueue {
    inner: Arc<Inner>,
}

impl RawQueue {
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
    pub fn size_unsafe(&self) -> usize {
        lock(&self.inner.state).size()
    }

    /// Offers `item` without waiting: buffers it if there is room or the strategy makes room,
    /// and returns whether it did. A full suspending queue, and a queue no longer open, reject
    /// it.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn offer_unsafe(&self, item: RawValue) -> bool {
        matches!(self.inner.update(|state| state.offer(item)), Offered::Accepted)
    }

    /// An effect that offers `item` and succeeds with whether the queue accepted it (`bool`).
    /// On a full suspending queue it waits, interruptibly, for room; interruption withdraws the
    /// item. The item moves into the queue, so the effect runs once; a second run dies.
    #[must_use]
    pub fn offer(&self, item: RawValue) -> RawEffect {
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
    /// accept (`Vec<RawValue>`): none for a sliding or unbounded queue, the overflow for a
    /// dropping one, and the rest once the queue stops accepting. A suspending queue buffers
    /// what fits and waits, interruptibly, until it has taken the rest; interruption withdraws
    /// what it has not taken. The effect runs once; a second run dies.
    #[must_use]
    pub fn offer_all(&self, items: Vec<RawValue>) -> RawEffect {
        let (slot, inner) = (Arc::new(Slot::new(items)), Arc::clone(&self.inner));
        let (attempting, waiting) = (Arc::clone(&slot), Arc::clone(&self.inner));
        or_wait(
            move || {
                let Some(items) = attempting.take() else { return Some(ran_twice()) };
                let offered = inner.update(|state| state.offer_all(items));
                if offered.waiting.is_empty() {
                    return Some(RawExit::Success(RawValue::owned(offered.rejected)));
                }
                // A suspending open queue rejects nothing, so only the waiting items remain.
                attempting.put(offered.waiting);
                None
            },
            move || {
                offer::suspend(&waiting, slot.take(), |rejected| {
                    RawExit::Success(RawValue::owned(rejected))
                })
            },
        )
    }

    /// Terminates an open queue: it accepts no new offers, and once takers have drained its
    /// items and suspended offers, every take fails with the cause `cause` builds, anew for each
    /// taker. Returns whether the queue was open.
    pub fn fail_cause_unsafe(&self, cause: impl Fn() -> RawCause + Send + Sync + 'static) -> bool {
        let cause: CauseFn = Arc::new(cause);
        self.inner.update(|state| state.fail(cause))
    }

    /// [`RawQueue::fail_cause_unsafe`] as an effect succeeding with its `bool`.
    #[must_use]
    pub fn fail_cause(&self, cause: impl Fn() -> RawCause + Send + Sync + 'static) -> RawEffect {
        let (queue, cause): (Self, CauseFn) = (self.clone(), Arc::new(cause));
        RawEffect::from_fn(move || {
            let cause = Arc::clone(&cause);
            verdict(queue.inner.update(|state| state.fail(cause)))
        })
    }

    /// Ends the queue at once: discards its items, rejects suspended offers, and makes every
    /// take fail — with the termination cause if the queue was terminating, otherwise with
    /// interruption. Returns whether the queue was not already done.
    pub fn shutdown_unsafe(&self) -> bool {
        self.inner.update(State::shutdown)
    }

    /// [`RawQueue::shutdown_unsafe`] as an effect succeeding with its `bool`.
    #[must_use]
    pub fn shutdown(&self) -> RawEffect {
        let queue = self.clone();
        RawEffect::from_fn(move || verdict(queue.shutdown_unsafe()))
    }

    /// Waits, interruptibly, for an item and succeeds with it; once the queue is done, fails
    /// with its termination cause.
    #[must_use]
    pub fn take(&self) -> RawEffect {
        claim(&self.inner, |inner| &inner.readers, |inner| inner.update(State::take).map(taken))
    }

    /// Waits, interruptibly, until at least `min` items are buffered (at most the capacity),
    /// then succeeds with up to `max` of them (`Vec<RawValue>`). A terminating queue yields what
    /// is left without waiting for `min`; once done, it fails with its termination cause. A
    /// `min` of `0` takes what is buffered without waiting.
    #[must_use]
    pub fn take_between(&self, min: usize, max: usize) -> RawEffect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            move |inner| inner.update(|state| state.take_between(min, max)).map(taken_all),
        )
    }

    /// Takes an item if one is buffered, without waiting.
    #[must_use]
    pub fn poll_unsafe(&self) -> Option<RawValue> {
        self.inner.update(State::poll)
    }

    /// [`RawQueue::poll_unsafe`] as an effect succeeding with its `Option<RawValue>`.
    #[must_use]
    pub fn poll(&self) -> RawEffect {
        let queue = self.clone();
        RawEffect::from_fn(move || RawExit::Success(RawValue::owned(queue.poll_unsafe())))
    }

    /// Waits, interruptibly, for an item and ends with the exit `inspect` builds from it,
    /// leaving it in the queue; once the queue is done, fails with its termination cause.
    /// `inspect` runs while the queue is locked, so it must not use the queue.
    #[must_use]
    pub fn peek(
        &self,
        inspect: impl Fn(&RawValue) -> RawExit + Send + Sync + 'static,
    ) -> RawEffect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            move |inner| {
                let peeked = match lock(&inner.state).peek()? {
                    Ok(item) => Ok(inspect(item)),
                    Err(cause) => Err(cause),
                };
                Some(peeked.unwrap_or_else(|cause| RawExit::Failure(cause())))
            },
        )
    }

    /// Takes every buffered item without waiting (`Vec<RawValue>`), admitting suspended offers
    /// into the room it makes.
    #[must_use]
    pub fn clear(&self) -> RawEffect {
        let queue = self.clone();
        RawEffect::from_fn(move || {
            RawExit::Success(RawValue::owned(queue.inner.update(State::clear)))
        })
    }

    /// Waits, interruptibly, until the queue is done: drained after termination, or shut down.
    #[must_use]
    pub fn await_done(&self) -> RawEffect {
        claim(
            &self.inner,
            |inner| &inner.readers,
            |inner| lock(&inner.state).is_done().then(RawExit::unit),
        )
    }
}

impl fmt::Debug for RawQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("RawQueue")
            .field("capacity", &state.capacity())
            .field("strategy", &state.strategy())
            .field("size", &state.size())
            .finish_non_exhaustive()
    }
}
