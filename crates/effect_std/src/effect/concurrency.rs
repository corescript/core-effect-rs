use std::fmt;

use crate::{Effectful, Unscoped};
use effect_rt::{Concurrency, Effect as RawEffect, Value as RawValue};

use crate::convert::{succeed_once, typed};
use crate::effect::Effect;

/// The failure [`crate::Effectful::timeout`] adds when an effect does not finish in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TimeoutError;

impl fmt::Display for TimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the effect timed out")
    }
}

impl std::error::Error for TimeoutError {}

fn typed_values<A: Send + 'static>(raw: RawEffect) -> RawEffect {
    raw.flat_map(typed(|values: Vec<RawValue>| {
        match values.into_iter().map(RawValue::take::<A>).collect::<Result<Vec<A>, _>>() {
            Ok(values) => succeed_once(values),
            Err(defect) => RawEffect::die(defect),
        }
    }))
}

impl<E, R> Effect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs every effect, succeeding with their values in input order.
    ///
    /// [`Concurrency::Sequential`] runs them in order on the running fiber; the other modes run
    /// each on a child fiber, and the first failure interrupts the rest.
    pub fn all<Eff: Effectful<Failure = E, Requirements = R, Scope = Unscoped>>(
        effects: impl IntoIterator<Item = Eff>,
        concurrency: Concurrency,
    ) -> Effect<Vec<Eff::Success>, E, R> {
        let effects = effects.into_iter().map(Effectful::into_raw);
        Effect::from_raw_unchecked(typed_values::<Eff::Success>(RawEffect::all(
            effects,
            concurrency,
        )))
    }

    /// Runs the effect `f` builds for each item, succeeding with their values in input order.
    pub fn for_each<T, Eff: Effectful<Failure = E, Requirements = R, Scope = Unscoped>>(
        items: impl IntoIterator<Item = T>,
        f: impl Fn(T) -> Eff,
        concurrency: Concurrency,
    ) -> Effect<Vec<Eff::Success>, E, R> {
        Self::all(items.into_iter().map(f), concurrency)
    }

    /// Runs every effect concurrently and succeeds with the first success, interrupting the rest;
    /// fails with every cause when none succeeds.
    pub fn race_all<Eff: Effectful<Failure = E, Requirements = R, Scope = Unscoped>>(
        effects: impl IntoIterator<Item = Eff>,
    ) -> Effect<Eff::Success, E, R> {
        Effect::from_raw_unchecked(RawEffect::race_all(
            effects.into_iter().map(Effectful::into_raw),
        ))
    }
}
