use std::collections::BTreeSet;
use std::convert::Infallible;

use effect_rt::{FiberId, RawEffect, RawExit, RawReason};

use crate::cause::{Cause, Reason};
use crate::convert::mismatch;
use crate::effect::Effect;
use crate::exit::Exit;

/// Restores the interruptibility that enclosed an [`Effect::uninterruptible_mask`].
#[derive(Debug, Clone, Copy)]
pub struct Restore(effect_rt::Restore);

impl Restore {
    /// `effect`, run with the interruptibility enclosing the mask.
    #[must_use]
    pub fn apply<A, E, R>(self, effect: Effect<A, E, R>) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.0.apply(effect.into_raw()))
    }
}

/// Borrows a raw exit as a typed exit of references.
fn borrow_exit<A: 'static, E: 'static>(exit: &RawExit) -> Exit<&A, &E> {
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
    /// Runs `self` in an interruptible region.
    #[must_use]
    pub fn interruptible(self) -> Self {
        Self::from_raw_unchecked(self.raw.interruptible())
    }

    /// Runs `self` in an uninterruptible region; interruption requested meanwhile takes effect
    /// when the region ends.
    #[must_use]
    pub fn uninterruptible(self) -> Self {
        Self::from_raw_unchecked(self.raw.uninterruptible())
    }

    /// Runs the effect `f` builds in an uninterruptible region. `f` receives a [`Restore`] that
    /// runs an inner effect with the interruptibility enclosing this region, staying
    /// uninterruptible inside an outer uninterruptible region.
    #[must_use]
    pub fn uninterruptible_mask(f: impl Fn(Restore) -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::uninterruptible_mask(move |restore| {
            f(Restore(restore)).raw
        }))
    }

    /// Runs `self` on a detached fiber: interrupting the caller returns at once while `self` is
    /// interrupted, and runs its finalizers, in the background.
    #[must_use]
    pub fn disconnect(self) -> Self {
        Self::from_raw_unchecked(self.raw.disconnect())
    }

    /// Runs `finalizer` after `self`, uninterruptibly, however `self` ends.
    #[must_use]
    pub fn ensuring<X>(self, finalizer: Effect<X, Infallible, R>) -> Self {
        Self::from_raw_unchecked(self.raw.ensuring(finalizer.raw))
    }

    /// Runs, uninterruptibly, the finalizer `f` builds from the exit of `self`, however it ended.
    #[must_use]
    pub fn on_exit<X>(
        self,
        f: impl Fn(Exit<&A, &E>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.on_exit(move |exit| f(borrow_exit::<A, E>(exit)).raw))
    }

    /// Runs, uninterruptibly, the finalizer `f` builds from the cause when `self` fails.
    #[must_use]
    pub fn on_error<X>(
        self,
        f: impl Fn(&Cause<&E>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.on_exit(move |exit| match borrow_exit::<A, E>(exit) {
            Exit::Success(_) => RawEffect::unit(),
            Exit::Failure(cause) => f(&cause).raw,
        }))
    }

    /// Runs, uninterruptibly, the finalizer `f` builds from the interrupting fibers when `self`
    /// is interrupted.
    #[must_use]
    pub fn on_interrupt<X>(
        self,
        f: impl Fn(&BTreeSet<FiberId>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.on_exit(move |exit| match exit.cause() {
            Some(cause) if cause.has_interrupts() => f(&cause.interruptors()).raw,
            _ => RawEffect::unit(),
        }))
    }
}
