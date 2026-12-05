use effect_rt::{Effect as RawEffect, Exit as RawExit, Reason as RawReason};

use crate::cause::{Cause, Reason};
use crate::convert::mismatch;
use crate::effect::Effect;
use crate::exit::Exit;

/// Restores the interruptibility that enclosed an [`Effect::uninterruptible_mask`].
#[derive(Debug, Clone, Copy)]
pub struct Restore(effect_rt::Restore);

impl Restore {
    /// `effect`, run with the interruptibility enclosing the mask.
    pub fn apply<A, E, R>(self, effect: Effect<A, E, R>) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.0.apply(effect.into_raw()))
    }
}

/// Borrows a raw exit as a typed exit of references.
pub(crate) fn borrow_exit<A: 'static, E: 'static>(exit: &RawExit) -> Exit<&A, &E> {
    match exit {
        RawExit::Success(value) => match value.downcast_ref::<A>() {
            Some(value) => Exit::Success(value),
            None => Exit::die(mismatch::<A>(value.type_name())),
        },
        RawExit::Failure(cause) => {
            let reasons = cause
                .reasons()
                .iter()
                .map(|reason| match reason {
                    RawReason::Fail(failure) => match failure.downcast_ref::<E>() {
                        Some(error) => Reason::Fail(error),
                        None => Reason::Die(mismatch::<E>(failure.type_name())),
                    },
                    RawReason::Die(defect) => Reason::Die(defect.clone()),
                    RawReason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id: *fiber_id },
                })
                .collect();
            Exit::Failure(Cause::from_parts(reasons, cause.annotations().clone()))
        }
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs the effect `f` builds in an uninterruptible region. `f` receives a [`Restore`] that
    /// runs an inner effect with the interruptibility enclosing this region, staying
    /// uninterruptible inside an outer uninterruptible region.
    pub fn uninterruptible_mask(f: impl Fn(Restore) -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::uninterruptible_mask(move |restore| {
            f(Restore(restore)).raw
        }))
    }
}
