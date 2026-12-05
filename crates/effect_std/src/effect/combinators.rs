use effect_rt::{Concurrency, Effect as RawEffect, Value as RawValue};

use crate::convert::{succeed_once, typed};

/// Runs `left`, then `right`, succeeding with both raw values.
pub(crate) fn both(left: RawEffect, right: RawEffect) -> RawEffect {
    RawEffect::all([left, right], Concurrency::Sequential).flat_map(typed(
        |values: Vec<RawValue>| {
            let mut values = values.into_iter();
            match (values.next(), values.next()) {
                (Some(left), Some(right)) => succeed_once((left, right)),
                _ => RawEffect::die(effect_rt::Defect::new(
                    "a pair of effects produced fewer than two values",
                )),
            }
        },
    ))
}
