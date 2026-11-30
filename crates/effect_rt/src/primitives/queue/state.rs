//! The queue's state machine, free of waiting: every operation runs under the queue's lock.
//!
//! Operations never drop an item or build a cause under the lock: discarded items collect in the
//! [`Fallout`] and termination causes are handed back, so user code runs after the lock is
//! released.

use std::collections::{HashMap, VecDeque};
use std::mem;
use std::sync::Arc;

use crate::cause::RawCause;
use crate::primitives::queue::{CauseFn, QueueStrategy};
use crate::value::RawValue;

/// Whether the queue accepts offers.
enum Status {
    Open,
    /// Terminated: no new offers; takers drain the buffer and the suspended offers.
    Closing(CauseFn),
    /// Drained or shut down: every take fails with the cause.
    Done(CauseFn),
}

/// An item a suspended offer holds out for the queue, and the offer's ticket.
struct Pending {
    ticket: u64,
    item: RawValue,
}

/// A suspended offer's progress: how many of its items are pending, and those turned away.
struct Ticket {
    outstanding: usize,
    rejected: Vec<RawValue>,
}

/// What became of an offered item.
pub(super) enum Offered {
    Accepted,
    Rejected(RawValue),
    /// A suspending queue has no room.
    Full(RawValue),
}

/// What became of several offered items.
pub(super) struct OfferedAll {
    pub(super) rejected: Vec<RawValue>,
    /// The items, in order, a suspending queue had no room for.
    pub(super) waiting: Vec<RawValue>,
}

/// Where an offer that may wait stands.
pub(super) enum Enqueued {
    /// Nothing waits; these items were turned away.
    Settled(Vec<RawValue>),
    /// The offer waits under this ticket.
    Waiting(u64),
}

/// What a change leaves to do once the lock is released: waiters to wake, items to drop.
#[derive(Default)]
pub(super) struct Fallout {
    pub(super) readers: bool,
    pub(super) writers: bool,
    pub(super) discarded: Vec<RawValue>,
}

pub(super) struct State {
    capacity: Option<usize>,
    strategy: QueueStrategy,
    items: VecDeque<RawValue>,
    /// Suspended offers' items, oldest first; only a full queue has any.
    pending: VecDeque<Pending>,
    tickets: HashMap<u64, Ticket>,
    next_ticket: u64,
    status: Status,
    fallout: Fallout,
}

impl State {
    pub(super) fn new(capacity: Option<usize>, strategy: QueueStrategy) -> Self {
        Self {
            capacity,
            strategy,
            items: VecDeque::new(),
            pending: VecDeque::new(),
            tickets: HashMap::new(),
            next_ticket: 0,
            status: Status::Open,
            fallout: Fallout::default(),
        }
    }

    pub(super) fn capacity(&self) -> Option<usize> {
        self.capacity
    }

    pub(super) fn strategy(&self) -> QueueStrategy {
        self.strategy
    }

    pub(super) fn size(&self) -> usize {
        self.items.len()
    }

    pub(super) fn is_done(&self) -> bool {
        matches!(self.status, Status::Done(_))
    }

    pub(super) fn take_fallout(&mut self) -> Fallout {
        mem::take(&mut self.fallout)
    }

    fn has_room(&self) -> bool {
        self.capacity.is_none_or(|capacity| self.items.len() < capacity)
    }

    fn push(&mut self, item: RawValue) {
        self.items.push_back(item);
        self.fallout.readers = true;
    }

    pub(super) fn offer(&mut self, item: RawValue) -> Offered {
        if !matches!(self.status, Status::Open) {
            return Offered::Rejected(item);
        }
        if self.has_room() {
            self.push(item);
            return Offered::Accepted;
        }
        match self.strategy {
            QueueStrategy::Suspend => Offered::Full(item),
            QueueStrategy::Dropping => Offered::Rejected(item),
            QueueStrategy::Sliding => match self.items.pop_front() {
                Some(oldest) => {
                    self.fallout.discarded.push(oldest);
                    self.push(item);
                    Offered::Accepted
                }
                None => Offered::Rejected(item),
            },
        }
    }

    pub(super) fn offer_all(&mut self, items: Vec<RawValue>) -> OfferedAll {
        let (mut rejected, mut waiting) = (Vec::new(), Vec::new());
        let mut items = items.into_iter();
        for item in items.by_ref() {
            match self.offer(item) {
                Offered::Accepted => {}
                Offered::Rejected(item) => rejected.push(item),
                Offered::Full(item) => {
                    waiting.push(item);
                    break;
                }
            }
        }
        waiting.extend(items);
        OfferedAll { rejected, waiting }
    }

    /// Offers `items` in order and, if the queue is full, queues the rest under a ticket.
    pub(super) fn offer_or_enqueue(&mut self, items: Vec<RawValue>) -> Enqueued {
        let OfferedAll { rejected, waiting } = self.offer_all(items);
        if waiting.is_empty() {
            return Enqueued::Settled(rejected);
        }
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.tickets.insert(ticket, Ticket { outstanding: waiting.len(), rejected });
        self.pending.extend(waiting.into_iter().map(|item| Pending { ticket, item }));
        Enqueued::Waiting(ticket)
    }

    /// The items the queue turned away, once nothing of the offer `ticket` is pending.
    pub(super) fn settled(&mut self, ticket: u64) -> Option<Vec<RawValue>> {
        match self.tickets.get(&ticket) {
            Some(progress) if progress.outstanding > 0 => None,
            _ => Some(self.tickets.remove(&ticket).map(|done| done.rejected).unwrap_or_default()),
        }
    }

    /// Withdraws what the offer `ticket` still holds out, discarding its items.
    pub(super) fn withdraw(&mut self, ticket: u64) {
        let rejected = self.tickets.remove(&ticket).map(|progress| progress.rejected);
        self.fallout.discarded.extend(rejected.into_iter().flatten());
        let (theirs, others): (VecDeque<_>, _) =
            mem::take(&mut self.pending).into_iter().partition(|pending| pending.ticket == ticket);
        self.pending = others;
        self.fallout.discarded.extend(theirs.into_iter().map(|pending| pending.item));
        self.settle();
    }

    fn resolve(&mut self, ticket: u64, rejected: Option<RawValue>) {
        if let Some(progress) = self.tickets.get_mut(&ticket) {
            progress.outstanding -= 1;
            progress.rejected.extend(rejected);
            if progress.outstanding == 0 {
                self.fallout.writers = true;
            }
        }
    }

    /// Moves suspended offers' items into the room takes have made.
    fn admit(&mut self) {
        while self.has_room() {
            let Some(Pending { ticket, item }) = self.pending.pop_front() else { break };
            self.push(item);
            self.resolve(ticket, None);
        }
    }

    /// Ends a terminating queue once nothing is left to take.
    fn settle(&mut self) {
        let drained = self.items.is_empty() && self.pending.is_empty();
        if let Status::Closing(cause) = &self.status
            && drained
        {
            self.status = Status::Done(Arc::clone(cause));
            self.fallout.readers = true;
        }
    }

    /// The next item: buffered, or, when a queue without room has none, a suspended offer's.
    fn next(&mut self) -> Option<RawValue> {
        if let Some(item) = self.items.pop_front() {
            return Some(item);
        }
        let Pending { ticket, item } = self.pending.pop_front()?;
        self.resolve(ticket, None);
        Some(item)
    }

    fn after_take(&mut self) {
        self.admit();
        self.settle();
    }

    /// The cause takers fail with, once the queue has terminated.
    fn termination(&self) -> Option<CauseFn> {
        match &self.status {
            Status::Open => None,
            Status::Closing(cause) | Status::Done(cause) => Some(Arc::clone(cause)),
        }
    }

    /// The next item; the termination cause once none is left; `None` to wait.
    pub(super) fn take(&mut self) -> Option<Result<RawValue, CauseFn>> {
        match self.next() {
            Some(item) => {
                self.after_take();
                Some(Ok(item))
            }
            None => self.termination().map(Err),
        }
    }

    /// Up to `max` buffered items once at least `min` (at most the capacity) are, or once the
    /// queue has terminated; `None` to wait.
    pub(super) fn take_between(
        &mut self,
        min: usize,
        max: usize,
    ) -> Option<Result<Vec<RawValue>, CauseFn>> {
        if let Status::Done(cause) = &self.status {
            return Some(Err(Arc::clone(cause)));
        }
        let min = min.min(self.capacity.map_or(usize::MAX, |capacity| capacity.max(1)));
        let handoff = self.capacity == Some(0) && !self.pending.is_empty();
        let ready = self.items.len() >= min || handoff || !matches!(self.status, Status::Open);
        if !ready {
            return None;
        }
        let mut taken: Vec<RawValue> = self.items.drain(..max.min(self.items.len())).collect();
        if taken.is_empty() && max > 0 {
            taken.extend(self.next());
        }
        self.after_take();
        Some(Ok(taken))
    }

    pub(super) fn poll(&mut self) -> Option<RawValue> {
        let item = self.next()?;
        self.after_take();
        Some(item)
    }

    /// The next item without taking it; the termination cause once none is left; `None` to
    /// wait.
    pub(super) fn peek(&self) -> Option<Result<&RawValue, CauseFn>> {
        let next = self.items.front().or_else(|| self.pending.front().map(|pending| &pending.item));
        match next {
            Some(item) => Some(Ok(item)),
            None => self.termination().map(Err),
        }
    }

    pub(super) fn clear(&mut self) -> Vec<RawValue> {
        let mut taken: Vec<RawValue> = self.items.drain(..).collect();
        if taken.is_empty() {
            taken.extend(self.next());
        }
        self.after_take();
        taken
    }

    /// Terminates an open queue with `cause`; returns whether it was open.
    pub(super) fn fail(&mut self, cause: CauseFn) -> bool {
        if !matches!(self.status, Status::Open) {
            return false;
        }
        self.status = Status::Closing(cause);
        self.fallout.readers = true;
        self.settle();
        true
    }

    /// Ends the queue at once, discarding its items and rejecting suspended offers; returns
    /// whether it was not already done.
    pub(super) fn shutdown(&mut self) -> bool {
        let cause = match &self.status {
            Status::Done(_) => return false,
            Status::Open => Arc::new(|| RawCause::interrupt(None)) as CauseFn,
            Status::Closing(cause) => Arc::clone(cause),
        };
        for Pending { ticket, item } in mem::take(&mut self.pending) {
            self.resolve(ticket, Some(item));
        }
        self.status = Status::Done(cause);
        self.fallout.readers = true;
        self.fallout.discarded.extend(self.items.drain(..));
        true
    }
}

#[cfg(test)]
mod tests;
