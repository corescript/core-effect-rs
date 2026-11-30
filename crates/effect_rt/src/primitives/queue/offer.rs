//! Offers that wait for room in a full suspending queue.

use std::sync::Arc;

use crate::defect::Defect;
use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::primitives::queue::Inner;
use crate::primitives::queue::state::Enqueued;
use crate::primitives::wait::{Slot, wait_until};
use crate::value::RawValue;

/// An effect that offers `items` and waits, interruptibly, until the queue has taken or turned
/// away each one; `verdict` builds its exit from the items turned away. `None` means the
/// offer's items already moved into the queue.
pub(super) fn suspend(
    inner: &Arc<Inner>,
    items: Option<Vec<RawValue>>,
    verdict: fn(Vec<RawValue>) -> RawExit,
) -> RawEffect {
    let Some(items) = items else {
        return RawEffect::die(Defect::new("a suspended queue offer lost its items"));
    };
    let slot = Arc::new(Slot::new(items));
    let inner = Arc::clone(inner);
    RawEffect::from_future(move || {
        let (inner, items) = (Arc::clone(&inner), slot.take().unwrap_or_default());
        async move { verdict(wait_for_room(inner, items).await) }
    })
}

async fn wait_for_room(inner: Arc<Inner>, items: Vec<RawValue>) -> Vec<RawValue> {
    let ticket = match inner.update(|state| state.offer_or_enqueue(items)) {
        Enqueued::Settled(rejected) => return rejected,
        Enqueued::Waiting(ticket) => ticket,
    };
    let signal = Arc::clone(&inner);
    let mut offer = SuspendedOffer { inner, ticket, settled: false };
    wait_until(&signal.writers, || offer.try_settle()).await
}

/// A suspended offer's claim on the queue; dropping it before it settles withdraws its items.
struct SuspendedOffer {
    inner: Arc<Inner>,
    ticket: u64,
    settled: bool,
}

impl SuspendedOffer {
    fn try_settle(&mut self) -> Option<Vec<RawValue>> {
        let ticket = self.ticket;
        let rejected = self.inner.update(|state| state.settled(ticket));
        self.settled = rejected.is_some();
        rejected
    }
}

impl Drop for SuspendedOffer {
    fn drop(&mut self) {
        if !self.settled {
            let ticket = self.ticket;
            self.inner.update(|state| state.withdraw(ticket));
        }
    }
}
