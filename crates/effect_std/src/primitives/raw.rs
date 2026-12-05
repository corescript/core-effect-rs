//! Typing helpers shared by the primitives: they convert values, never add behavior.
//!
//! Conversions run as `map` steps, which the runtime applies in the step that produced the
//! value, so a value a primitive handed over is never dropped by interruption on its way to the
//! caller. A value of an unexpected type passes through unchanged, and the typed continuation
//! that receives it reports the mismatch as a defect.

use std::any::Any;
use std::sync::Arc;

use effect_rt::{Effect as RawEffect, Exit as RawExit, Value as RawValue};

use crate::effect::Effect;

/// An effect that succeeds with what `f` returns each time it runs. Needs no bounds on the
/// failure type or environment, since it can neither fail nor use a service.
pub(super) fn sync<T: Send + 'static, E, R>(
    f: impl Fn() -> T + Send + Sync + 'static,
) -> Effect<T, E, R> {
    Effect::from_raw_unchecked(RawEffect::from_fn(move || RawExit::Success(RawValue::owned(f()))))
}

/// `raw`, with a `T` value converted by `convert`.
pub(super) fn convert<T: Any>(
    raw: RawEffect,
    convert: impl Fn(T) -> RawValue + Send + Sync + 'static,
) -> RawEffect {
    raw.map(move |value| {
        if value.is::<T>() {
            value.take::<T>().map_or_else(RawValue::owned, &convert)
        } else {
            value
        }
    })
}

/// Erased items as a `Vec<A>`.
pub(super) fn items<A: Send + 'static>(items: Vec<RawValue>) -> RawValue {
    match items.into_iter().map(RawValue::take::<A>).collect::<Result<Vec<A>, _>>() {
        Ok(items) => RawValue::owned(items),
        Err(defect) => RawValue::owned(defect),
    }
}

/// An erased optional item as an `Option<A>`.
pub(super) fn optional<A: Send + 'static>(item: Option<RawValue>) -> RawValue {
    match item.map(RawValue::take::<A>).transpose() {
        Ok(item) => RawValue::owned(item),
        Err(defect) => RawValue::owned(defect),
    }
}

/// A shared message as an `A`, moved out when this was its last owner and cloned otherwise.
pub(super) fn message<A: Clone + Send + Sync + 'static>(
    message: Arc<dyn Any + Send + Sync>,
) -> Result<A, Arc<dyn Any + Send + Sync>> {
    message.downcast::<A>().map(Arc::unwrap_or_clone)
}

/// Shared messages as a `Vec<A>`.
pub(super) fn messages<A: Clone + Send + Sync + 'static>(
    messages: Vec<Arc<dyn Any + Send + Sync>>,
) -> RawValue {
    match messages.into_iter().map(message::<A>).collect::<Result<Vec<A>, _>>() {
        Ok(messages) => RawValue::owned(messages),
        Err(other) => RawValue::owned(other),
    }
}
