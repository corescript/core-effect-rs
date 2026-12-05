use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::wait::{or_wait, wait_until};
use crate::sync::lock;
use crate::value::Value;

/// A fiber waiting for permits: how many it still needs.
struct Waiter {
    id: u64,
    needed: usize,
}

/// The fibers waiting under one key, oldest first.
struct Partition<K> {
    key: K,
    waiters: VecDeque<Waiter>,
}

/// While any fiber waits, no permit is free: every release goes to the waiters first, and only
/// the waiter in turn — the oldest of the front partition — holds permits short of its request.
struct State<K> {
    available: usize,
    /// Partitions with waiters, in turn order.
    partitions: VecDeque<Partition<K>>,
    /// Waiters that hold every permit they asked for but have not yet proceeded.
    granted: HashSet<u64>,
    next_id: u64,
}

impl<K: Eq> State<K> {
    fn try_take(&mut self, permits: usize) -> bool {
        let free = self.available >= permits;
        if free {
            self.available -= permits;
        }
        free
    }

    /// Queues a waiter for `permits` under `key`, giving it the free permits now.
    fn enqueue(&mut self, key: K, permits: usize) -> u64 {
        let (id, needed) = (self.next_id, permits - self.available);
        self.next_id += 1;
        self.available = 0;
        let waiter = Waiter { id, needed };
        match self.partitions.iter_mut().find(|partition| partition.key == key) {
            Some(partition) => partition.waiters.push_back(waiter),
            None => self.partitions.push_back(Partition { key, waiters: VecDeque::from([waiter]) }),
        }
        id
    }

    /// Hands `permits` to the waiter in turn until it holds all it asked for, then passes the
    /// turn to the next partition, and frees what no waiter needs, up to `capacity`. Returns
    /// whether some waiter now holds every permit it asked for.
    fn release(&mut self, mut permits: usize, capacity: usize) -> bool {
        let mut granted = false;
        while permits > 0 {
            let Some(mut partition) = self.partitions.pop_front() else {
                self.available = self.available.saturating_add(permits).min(capacity);
                break;
            };
            if let Some(waiter) = partition.waiters.front_mut() {
                let given = permits.min(waiter.needed);
                waiter.needed -= given;
                permits -= given;
                if waiter.needed > 0 {
                    self.partitions.push_front(partition);
                    break;
                }
                self.granted.insert(waiter.id);
                partition.waiters.pop_front();
                granted = true;
            }
            if !partition.waiters.is_empty() {
                self.partitions.push_back(partition);
            }
        }
        granted
    }

    /// Removes the waiter `id`, which asked for `permits`, and returns the permits it held.
    fn withdraw(&mut self, id: u64, permits: usize) -> usize {
        if self.granted.remove(&id) {
            return permits;
        }
        for index in 0..self.partitions.len() {
            let waiters = &mut self.partitions[index].waiters;
            if let Some(position) = waiters.iter().position(|waiter| waiter.id == id) {
                let needed = waiters.remove(position).map_or(permits, |waiter| waiter.needed);
                if waiters.is_empty() {
                    self.partitions.remove(index);
                }
                return permits - needed;
            }
        }
        0
    }
}

struct Inner<K> {
    capacity: usize,
    state: Mutex<State<K>>,
    granted: Notify,
}

impl<K: Eq> Inner<K> {
    fn release(&self, permits: usize) -> usize {
        let (granted, available) = {
            let mut state = lock(&self.state);
            let granted = state.release(permits, self.capacity);
            (granted, state.available)
        };
        if granted {
            self.granted.notify_waiters();
        }
        available
    }
}

/// A queued request for permits; dropping it before it is granted withdraws the request and
/// gives back the permits it received.
struct Request<K: Eq> {
    inner: Arc<Inner<K>>,
    id: u64,
    permits: usize,
    granted: bool,
}

impl<K: Eq> Request<K> {
    fn try_proceed(&mut self) -> Option<()> {
        self.granted = lock(&self.inner.state).granted.remove(&self.id);
        self.granted.then_some(())
    }
}

impl<K: Eq> Drop for Request<K> {
    fn drop(&mut self) {
        if !self.granted {
            let held = lock(&self.inner.state).withdraw(self.id, self.permits);
            self.inner.release(held);
        }
    }
}

/// A semaphore whose permits are shared fairly between partitions: Effect's
/// `PartitionedSemaphore`, erased.
///
/// All partitions draw on one pool of permits. While fibers wait, the partitions take turns: the
/// oldest waiter of the partition in turn receives released permits until it holds all it asked
/// for, then the next partition's turn begins, so a busy partition cannot starve a quiet one.
/// Only the waiter in turn ever holds part of its request, so requests for several permits
/// cannot deadlock each holding a share. A waiter interrupted before it proceeds gives back the
/// permits it had received.
///
/// ```
/// use effect_rt::{Context, Effect, PartitionedSemaphore};
///
/// let semaphore = PartitionedSemaphore::new(3);
/// let effect = semaphore.with_permits("tenant-a", 2, Effect::unit());
/// assert!(effect_rt::run_sync(effect, Context::empty()).is_success());
/// assert_eq!(semaphore.available(), 3);
/// ```
pub struct PartitionedSemaphore<K> {
    inner: Arc<Inner<K>>,
}

impl<K> PartitionedSemaphore<K>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
{
    /// A partitioned semaphore with `permits` permits, all free.
    #[must_use]
    pub fn new(permits: usize) -> Self {
        let state = State {
            available: permits,
            partitions: VecDeque::new(),
            granted: HashSet::new(),
            next_id: 0,
        };
        let inner = Inner { capacity: permits, state: Mutex::new(state), granted: Notify::new() };
        Self { inner: Arc::new(inner) }
    }

    /// The total number of permits.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.inner.capacity
    }

    /// How many permits are free now.
    #[must_use]
    pub fn available(&self) -> usize {
        lock(&self.inner.state).available
    }

    /// Waits, interruptibly, until the partition `key` has received `permits` permits. Asking
    /// for more permits than the semaphore has never completes.
    pub fn take(&self, key: K, permits: usize) -> Effect {
        if permits > self.inner.capacity {
            return Effect::never();
        }
        let (attempting, waiting) = (Arc::clone(&self.inner), Arc::clone(&self.inner));
        or_wait(
            move || lock(&attempting.state).try_take(permits).then(Exit::unit),
            move || queued(Arc::clone(&waiting), key.clone(), permits),
        )
    }

    /// Releases `permits` permits, handing them to waiters first; returns how many are free.
    #[expect(clippy::must_use_candidate, reason = "the result only reports what the call changed")]
    pub fn release_sync(&self, permits: usize) -> usize {
        self.inner.release(permits)
    }

    /// [`PartitionedSemaphore::release_sync`] as an effect succeeding with the free permits
    /// (`usize`).
    pub fn release(&self, permits: usize) -> Effect {
        let inner = Arc::clone(&self.inner);
        Effect::from_fn(move || Exit::Success(Value::owned(inner.release(permits))))
    }

    /// Runs `effect` holding `permits` permits for the partition `key`: waits for them
    /// interruptibly, takes and releases them uninterruptibly, and runs `effect` with the
    /// caller's interruptibility. The permits are released however `effect` ends.
    pub fn with_permits(&self, key: K, permits: usize, effect: Effect) -> Effect {
        let (take, release) = (self.take(key, permits), self.release(permits));
        Effect::uninterruptible_mask(move |restore| {
            let guarded = restore.apply(effect.clone()).ensuring(release.clone());
            restore.apply(take.clone()).zip_right(guarded)
        })
    }
}

/// Waits, interruptibly, for a request queued when the free permits did not suffice.
fn queued<K>(inner: Arc<Inner<K>>, key: K, permits: usize) -> Effect
where
    K: Eq + Clone + Send + Sync + 'static,
{
    Effect::from_future(move || {
        let (inner, key) = (Arc::clone(&inner), key.clone());
        async move {
            let id = {
                let mut state = lock(&inner.state);
                if state.try_take(permits) {
                    return Exit::unit();
                }
                state.enqueue(key, permits)
            };
            let signal = Arc::clone(&inner);
            let mut request = Request { inner, id, permits, granted: false };
            wait_until(&signal.granted, || request.try_proceed()).await;
            Exit::unit()
        }
    })
}

impl<K> Clone for PartitionedSemaphore<K> {
    fn clone(&self) -> Self {
        Self { inner: Arc::clone(&self.inner) }
    }
}

impl<K> fmt::Debug for PartitionedSemaphore<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartitionedSemaphore")
            .field("capacity", &self.inner.capacity)
            .finish_non_exhaustive()
    }
}
