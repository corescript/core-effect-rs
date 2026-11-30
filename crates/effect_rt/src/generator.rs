use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use crate::effect::RawEffect;
use crate::sync::lock;
use crate::value::RawValue;

#[derive(Default)]
struct SlotState {
    yielded: Option<RawEffect>,
    resumed: Option<RawValue>,
    overlapping_yields: bool,
}

/// The channel between a generator's future and the fiber driving it.
///
/// The generator awaits [`GenSlot::yield_effect`]; the fiber runs the yielded effect on its own
/// run loop and resumes the generator with the effect's value.
#[derive(Clone, Default)]
pub struct GenSlot {
    state: Arc<Mutex<SlotState>>,
}

/// What the fiber finds in a generator's slot after polling it.
pub(crate) enum Yielded {
    Effect(RawEffect),
    Nothing,
    Overlapping,
}

impl GenSlot {
    /// Suspends the generator until the fiber has run `effect`, then returns its value.
    pub fn yield_effect(&self, effect: RawEffect) -> GenYield {
        GenYield { slot: self.clone(), effect: Some(effect) }
    }

    pub(crate) fn take_yielded(&self) -> Yielded {
        let mut state = lock(&self.state);
        if state.overlapping_yields {
            return Yielded::Overlapping;
        }
        state.yielded.take().map_or(Yielded::Nothing, Yielded::Effect)
    }

    pub(crate) fn resume(&self, value: RawValue) {
        lock(&self.state).resumed = Some(value);
    }
}

impl fmt::Debug for GenSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenSlot").finish_non_exhaustive()
    }
}

/// A pending yield of an effect from a generator; resolves to the effect's value.
#[must_use = "a yield does nothing until the generator awaits it"]
pub struct GenYield {
    slot: GenSlot,
    effect: Option<RawEffect>,
}

impl Future for GenYield {
    type Output = RawValue;

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<RawValue> {
        let effect = self.effect.take();
        let mut state = lock(&self.slot.state);
        if let Some(effect) = effect {
            if state.yielded.is_some() {
                state.overlapping_yields = true;
            } else {
                state.yielded = Some(effect);
            }
            return Poll::Pending;
        }
        state.resumed.take().map_or(Poll::Pending, Poll::Ready)
    }
}

impl fmt::Debug for GenYield {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GenYield").field("started", &self.effect.is_none()).finish()
    }
}
