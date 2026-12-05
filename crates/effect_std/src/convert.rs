//! Conversions between the typed values of this crate and `effect_rt`'s erased ones.
//!
//! Every typed effect carries the types its raw effect produces, so a failed downcast means a
//! raw effect was asserted to have the wrong type. Each one becomes a
//! [`TypeMismatchDefect`](effect_rt::TypeMismatchDefect) defect, never a panic.

use effect_rt::{
    Cause as RawCause, Defect, Effect as RawEffect, Exit as RawExit, Failure as RawFailure,
    Reason as RawReason, Value as RawValue,
};

use crate::cause::{Cause, Reason};
use crate::exit::Exit;

/// An effect that succeeds once with `value`.
pub(crate) fn succeed_once<A: Send + 'static>(value: A) -> RawEffect {
    RawEffect::once(RawExit::Success(RawValue::owned(value)))
}

/// An effect that fails once with `cause`.
pub(crate) fn fail_once<E: Send + Sync + 'static>(cause: Cause<E>) -> RawEffect {
    RawEffect::once(RawExit::Failure(cause_to_raw(cause)))
}

/// A continuation that moves its value out as an `A` before calling `next`.
pub(crate) fn typed<A: 'static>(
    next: impl Fn(A) -> RawEffect + Send + Sync + 'static,
) -> impl Fn(RawValue) -> RawEffect + Send + Sync + 'static {
    move |value| match value.take::<A>() {
        Ok(value) => next(value),
        Err(defect) => RawEffect::die(defect),
    }
}

/// A failure handler that types the cause before calling `next`.
pub(crate) fn typed_cause<E: Send + Sync + 'static>(
    next: impl Fn(Cause<E>) -> RawEffect + Send + Sync + 'static,
) -> impl Fn(RawCause) -> RawEffect + Send + Sync + 'static {
    move |cause| next(cause_from_raw(cause))
}

pub(crate) fn cause_to_raw<E: Send + Sync + 'static>(cause: Cause<E>) -> RawCause {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            Reason::Fail(error) => RawReason::Fail(RawFailure::new(error)),
            Reason::Die(defect) => RawReason::Die(defect),
            Reason::Interrupt { fiber_id } => RawReason::Interrupt { fiber_id },
        })
        .collect();
    RawCause::from_parts(reasons, annotations)
}

pub(crate) fn cause_from_raw<E: Send + Sync + 'static>(cause: RawCause) -> Cause<E> {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            RawReason::Fail(failure) => failure.take::<E>().map_or_else(Reason::Die, Reason::Fail),
            RawReason::Die(defect) => Reason::Die(defect),
            RawReason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id },
        })
        .collect();
    Cause::from_parts(reasons, annotations)
}

/// Like [`cause_from_raw`], cloning failures that are still shared with another owner, such as
/// the cause of a memoized layer that every dependent observes.
pub(crate) fn cause_from_shared_raw<E: Clone + Send + Sync + 'static>(cause: RawCause) -> Cause<E> {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            RawReason::Fail(failure) => {
                failure.take_cloned::<E>().map_or_else(Reason::Die, Reason::Fail)
            }
            RawReason::Die(defect) => Reason::Die(defect),
            RawReason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id },
        })
        .collect();
    Cause::from_parts(reasons, annotations)
}

pub(crate) fn exit_from_raw<A: 'static, E: Send + Sync + 'static>(exit: RawExit) -> Exit<A, E> {
    match exit {
        RawExit::Success(value) => match value.take::<A>() {
            Ok(value) => Exit::Success(value),
            Err(defect) => Exit::die(defect),
        },
        RawExit::Failure(cause) => Exit::Failure(cause_from_raw(cause)),
    }
}

pub(crate) fn exit_to_raw<A: Send + 'static, E: Send + Sync + 'static>(
    exit: Exit<A, E>,
) -> RawExit {
    match exit {
        Exit::Success(value) => RawExit::Success(RawValue::owned(value)),
        Exit::Failure(cause) => RawExit::Failure(cause_to_raw(cause)),
    }
}

/// Checks a value from an untyped source, turning a mismatch into a defect exit.
pub(crate) fn checked<A: Send + 'static>(value: RawValue) -> RawExit {
    if value.is::<A>() {
        RawExit::Success(value)
    } else {
        RawExit::die(mismatch::<A>(value.type_name()))
    }
}

pub(crate) fn mismatch<A>(actual: &'static str) -> Defect {
    Defect::with_payload(effect_rt::TypeMismatchDefect::new(std::any::type_name::<A>(), actual))
}
