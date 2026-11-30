//! The pubsub's state machine, free of waiting: every operation runs under the pubsub's lock.
//!
//! Messages leave the buffer through the [`Fallout`], so a message's last owner is dropped after
//! the lock is released.

use std::collections::{HashMap, VecDeque};
use std::mem;
use std::sync::Arc;

use crate::fiber_id::FiberId;
use crate::primitives::pubsub::Message;
use crate::primitives::queue::QueueStrategy;

/// A buffered message and how many current subscribers have yet to take it.
struct Entry {
    message: Message,
    unread: usize,
}

/// What became of a published message.
pub(super) enum Published {
    Accepted,
    Rejected,
    /// A suspending pubsub has no room.
    Full,
    /// The pubsub was shut down, by this fiber when one did it.
    Shutdown(Option<FiberId>),
}

/// A taker's subscription has ended, or its pubsub shut down.
pub(super) struct Ended;

/// What a change leaves to do once the lock is released: waiters to wake, messages to drop.
#[derive(Default)]
pub(super) struct Fallout {
    pub(super) readers: bool,
    pub(super) writers: bool,
    pub(super) discarded: Vec<Message>,
}

pub(super) struct State {
    capacity: Option<usize>,
    strategy: QueueStrategy,
    messages: VecDeque<Entry>,
    /// The sequence number of the oldest buffered message.
    head: u64,
    /// Each subscriber's next sequence number.
    subscribers: HashMap<u64, u64>,
    next_subscriber: u64,
    shutdown: Option<Option<FiberId>>,
    fallout: Fallout,
}

impl State {
    pub(super) fn new(capacity: Option<usize>, strategy: QueueStrategy) -> Self {
        Self {
            capacity,
            strategy,
            messages: VecDeque::new(),
            head: 0,
            subscribers: HashMap::new(),
            next_subscriber: 0,
            shutdown: None,
            fallout: Fallout::default(),
        }
    }

    pub(super) fn capacity(&self) -> Option<usize> {
        self.capacity
    }

    pub(super) fn size(&self) -> usize {
        self.messages.len()
    }

    pub(super) fn is_shutdown(&self) -> bool {
        self.shutdown.is_some()
    }

    pub(super) fn take_fallout(&mut self) -> Fallout {
        mem::take(&mut self.fallout)
    }

    fn tail(&self) -> u64 {
        self.head + self.messages.len() as u64
    }

    fn has_room(&self) -> bool {
        self.capacity.is_none_or(|capacity| self.messages.len() < capacity)
    }

    fn push(&mut self, message: &Message) {
        let unread = self.subscribers.len();
        self.messages.push_back(Entry { message: Arc::clone(message), unread });
        self.fallout.readers = true;
    }

    fn drop_oldest(&mut self) -> bool {
        let Some(oldest) = self.messages.pop_front() else { return false };
        self.head += 1;
        self.fallout.discarded.push(oldest.message);
        true
    }

    /// Drops the messages every subscriber has taken.
    fn trim(&mut self) {
        while self.messages.front().is_some_and(|entry| entry.unread == 0) {
            self.drop_oldest();
            self.fallout.writers = true;
        }
    }

    pub(super) fn publish(&mut self, message: &Message) -> Published {
        if let Some(by) = self.shutdown {
            return Published::Shutdown(by);
        }
        if self.subscribers.is_empty() {
            return Published::Accepted;
        }
        if self.has_room() {
            self.push(message);
            return Published::Accepted;
        }
        match self.strategy {
            QueueStrategy::Suspend => Published::Full,
            QueueStrategy::Dropping => Published::Rejected,
            QueueStrategy::Sliding => {
                if !self.drop_oldest() {
                    return Published::Rejected;
                }
                self.push(message);
                Published::Accepted
            }
        }
    }

    /// Registers a subscriber that receives messages published from now on; after a shutdown,
    /// the subscriber has already ended.
    pub(super) fn subscribe(&mut self) -> u64 {
        let id = self.next_subscriber;
        self.next_subscriber += 1;
        if self.shutdown.is_none() {
            let tail = self.tail();
            self.subscribers.insert(id, tail);
        }
        id
    }

    /// The subscriber's next sequence number and how many messages wait for it.
    fn unread(&self, subscriber: u64) -> Result<(u64, usize), Ended> {
        let cursor = (*self.subscribers.get(&subscriber).ok_or(Ended)?).max(self.head);
        let unread = usize::try_from(self.tail() - cursor).unwrap_or(usize::MAX);
        Ok((cursor, unread))
    }

    pub(super) fn remaining(&self, subscriber: u64) -> Option<usize> {
        self.unread(subscriber).ok().map(|(_, unread)| unread)
    }

    /// Takes `count` messages for the subscriber, starting at `cursor`.
    fn read(&mut self, subscriber: u64, cursor: u64, count: usize) -> Vec<Message> {
        let start = usize::try_from(cursor - self.head).unwrap_or(usize::MAX);
        let taken = self
            .messages
            .range_mut(start..start + count)
            .map(|entry| {
                entry.unread -= 1;
                Arc::clone(&entry.message)
            })
            .collect();
        self.subscribers.insert(subscriber, cursor + count as u64);
        self.trim();
        taken
    }

    /// The subscriber's next message; `None` to wait.
    pub(super) fn take(&mut self, subscriber: u64) -> Option<Result<Message, Ended>> {
        match self.unread(subscriber) {
            Err(ended) => Some(Err(ended)),
            Ok((_, 0)) => None,
            Ok((cursor, _)) => self.read(subscriber, cursor, 1).pop().map(Ok),
        }
    }

    /// Up to `max` messages once at least `min` (at most the capacity) wait for the subscriber;
    /// `None` to wait.
    pub(super) fn take_between(
        &mut self,
        subscriber: u64,
        min: usize,
        max: usize,
    ) -> Option<Result<Vec<Message>, Ended>> {
        let (cursor, unread) = match self.unread(subscriber) {
            Ok(unread) => unread,
            Err(ended) => return Some(Err(ended)),
        };
        let min = min.min(self.capacity.map_or(usize::MAX, |capacity| capacity.max(1)));
        (unread >= min).then(|| Ok(self.read(subscriber, cursor, unread.min(max))))
    }

    /// Ends the subscriber: its unread messages no longer hold room.
    pub(super) fn unsubscribe(&mut self, subscriber: u64) {
        let Ok((cursor, unread)) = self.unread(subscriber) else { return };
        self.subscribers.remove(&subscriber);
        let start = usize::try_from(cursor - self.head).unwrap_or(usize::MAX);
        for entry in self.messages.range_mut(start..start + unread) {
            entry.unread -= 1;
        }
        self.trim();
        self.fallout.readers = true;
        self.fallout.writers = true;
    }

    /// Shuts down, by `by` when a fiber did it: ends every subscriber and discards every
    /// message. Returns whether the pubsub was running.
    pub(super) fn shutdown(&mut self, by: Option<FiberId>) -> bool {
        if self.shutdown.is_some() {
            return false;
        }
        self.shutdown = Some(by);
        self.subscribers.clear();
        self.fallout.discarded.extend(self.messages.drain(..).map(|entry| entry.message));
        self.fallout.readers = true;
        self.fallout.writers = true;
        true
    }
}
