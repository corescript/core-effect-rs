use std::any::Any;
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use effect_rt::{Effect as RawEffect, Exit as RawExit, FiberId, ForkOptions, Value as RawValue};

use crate::context::{reference_value, service_entry};
use crate::convert::{cause_from_shared_raw, fail_once, succeed_once, typed, typed_cause};
use crate::effect::{borrow_exit, reject_failures};
use crate::layer::{ambient_memo, provide_layer};
use crate::observability::traced;
use crate::scoped::{current_scope, typed_fiber};
use crate::{
    Cause, CombineScope, Context, Effect, Exit, Fiber, Layer, NoRequirements, Reference, Schedule,
    Scope, ScopeKind, ScopedEffect, Service, Single, TimeoutError, Unscoped,
};

/// Shared lazy combinators for built-in and application-defined effects.
///
/// Implement [`Effectful::into_effect`] with a safe typed computation. Mapping preserves its
/// scope requirement; sequencing and recovery combine the requirements of both computations.
/// Import this trait (or the prelude) to use its methods.
#[diagnostic::on_unimplemented(message = "`{Self}` is not an effect this body can yield")]
#[expect(
    clippy::type_complexity,
    reason = "associated outputs retain both inputs' scope requirements"
)]
pub trait Effectful: Sized {
    /// The successful result.
    type Success: Send + 'static;
    /// The recoverable failure type.
    type Failure: Send + Sync + 'static;
    /// The services the computation requires.
    type Requirements: 'static;
    /// Whether an enclosing resource scope is required.
    type Scope: ScopeKind;

    /// Converts into the concrete typed effect, preserving every requirement.
    #[must_use]
    fn into_effect(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements>;

    /// Erases the channels for low-level runtime interop.
    fn into_raw(self) -> effect_rt::Effect {
        Self::Scope::into_raw(self.into_effect())
    }

    /// Transforms the success value without changing its scope requirement.
    #[must_use]
    fn map<B: Send + 'static>(
        self,
        f: impl Fn(Self::Success) -> B + Send + Sync + 'static,
    ) -> <Self::Scope as ScopeKind>::Output<B, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(
            self.into_raw().flat_map(typed(move |value: Self::Success| succeed_once(f(value)))),
        )
    }

    /// Replaces the success value, cloned for each run.
    #[must_use]
    #[expect(
        clippy::wrong_self_convention,
        reason = "this lazy combinator replaces a future result rather than converting a value"
    )]
    fn as_value<B: Clone + Send + Sync + 'static>(
        self,
        value: B,
    ) -> <Self::Scope as ScopeKind>::Output<B, Self::Failure, Self::Requirements> {
        self.map(move |_| value.clone())
    }

    /// Discards the successful value.
    #[must_use]
    fn discard(self) -> <Self::Scope as ScopeKind>::Output<(), Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().map(|_| RawValue::unit()))
    }

    /// Runs the computation built from the success value, preserving either scope requirement.
    #[must_use]
    fn flat_map<Next>(
        self,
        f: impl Fn(Self::Success) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Next::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().flat_map(typed(move |value: Self::Success| f(value).into_raw())),
        )
    }

    /// Runs the computation produced by this computation, retaining either scope requirement.
    #[must_use]
    fn flatten<Next>(
        self,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Next::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Self: Effectful<Success = Next>,
        Next:
            Effectful<Failure = Self::Failure, Requirements = Self::Requirements> + Send + 'static,
        Self::Scope: CombineScope<Next::Scope>,
    {
        self.flat_map(|inner| inner)
    }

    /// Applies a synchronous fallible transformation to the success value.
    #[must_use]
    fn try_map<B: Send + 'static>(
        self,
        f: impl Fn(Self::Success) -> Result<B, Self::Failure> + Send + Sync + 'static,
    ) -> <Self::Scope as ScopeKind>::Output<B, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().flat_map(typed(
            move |value: Self::Success| match f(value) {
                Ok(value) => succeed_once(value),
                Err(error) => fail_once(Cause::fail(error)),
            },
        )))
    }

    /// Runs an observation effect, retaining the original success value.
    #[must_use]
    fn tap<Next>(
        self,
        f: impl Fn(&Self::Success) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().flat_map(typed(move |value: Self::Success| {
                f(&value).into_raw().zip_right(succeed_once(value))
            })),
        )
    }

    /// Observes the first recoverable error and then fails with the original cause.
    #[must_use]
    fn tap_error<Next>(
        self,
        f: impl Fn(&Self::Failure) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(move |cause: Cause<Self::Failure>| {
                let observed = if cause.is_recoverable() {
                    cause.first_error().map(|error| f(error).into_raw())
                } else {
                    None
                };
                match observed {
                    Some(observed) => observed.zip_right(fail_once(cause)),
                    None => fail_once(cause),
                }
            })),
        )
    }

    /// Observes any failure and then fails with the original cause.
    #[must_use]
    fn tap_cause<Next>(
        self,
        f: impl Fn(&Cause<Self::Failure>) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(move |cause: Cause<Self::Failure>| {
                f(&cause).into_raw().zip_right(fail_once(cause))
            })),
        )
    }

    /// Observes the first defect and then fails with the original cause.
    #[must_use]
    fn tap_defect<Next>(
        self,
        f: impl Fn(&effect_rt::Defect) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(move |cause: Cause<Self::Failure>| {
                let observed = cause.first_defect().map(|defect| f(defect).into_raw());
                match observed {
                    Some(observed) => observed.zip_right(fail_once(cause)),
                    None => fail_once(cause),
                }
            })),
        )
    }

    /// Runs both computations sequentially, retaining both values.
    #[must_use]
    fn zip<Next>(
        self,
        that: Next,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        (Self::Success, Next::Success),
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            crate::effect::both(self.into_raw(), that.into_raw()).flat_map(typed(
                |(left, right): (RawValue, RawValue)| match (
                    left.take::<Self::Success>(),
                    right.take::<Next::Success>(),
                ) {
                    (Ok(left), Ok(right)) => succeed_once((left, right)),
                    (Err(defect), _) | (_, Err(defect)) => RawEffect::die(defect),
                },
            )),
        )
    }

    /// Runs both computations sequentially, retaining the first value.
    #[must_use]
    fn zip_left<Next>(
        self,
        that: Next,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        let that = that.into_raw();
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().flat_map(move |value| {
                that.clone().zip_right(RawEffect::once(RawExit::Success(value)))
            }),
        )
    }

    /// Runs both computations sequentially, retaining the second value.
    #[must_use]
    fn zip_right<Next>(
        self,
        that: Next,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Next::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().zip_right(that.into_raw()),
        )
    }

    /// Waits on the fiber's clock before running this computation.
    #[must_use]
    fn delay(
        self,
        duration: Duration,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(RawEffect::sleep(duration).zip_right(self.into_raw()))
    }

    /// Reports a span to the fiber's tracer and annotates failures with it.
    #[must_use]
    fn with_span(
        self,
        name: impl Into<Arc<str>>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(traced(self.into_raw(), name.into()))
    }

    /// Transforms every typed error.
    #[must_use]
    fn map_error<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(Self::Failure) -> E2 + Send + Sync + 'static,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, E2, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().catch_cause(typed_cause(
            move |cause: Cause<Self::Failure>| fail_once(cause.map_error(&f)),
        )))
    }

    /// Recovers from the first typed error; defects bypass the handler.
    #[must_use]
    fn catch<Next>(
        self,
        f: impl Fn(Self::Failure) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Next::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Success = Self::Success, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(move |cause: Cause<Self::Failure>| {
                if !cause.is_recoverable() {
                    return fail_once(reject_failures::<Self::Failure, Next::Failure>(cause));
                }
                match cause.into_error() {
                    Ok(error) => f(error).into_raw(),
                    Err(cause) => fail_once(reject_failures::<Self::Failure, Next::Failure>(cause)),
                }
            })),
        )
    }

    /// Recovers when the first typed error satisfies the predicate.
    #[must_use]
    fn catch_if<Next>(
        self,
        predicate: impl Fn(&Self::Failure) -> bool + Send + Sync + 'static,
        f: impl Fn(Self::Failure) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<
                Success = Self::Success,
                Failure = Self::Failure,
                Requirements = Self::Requirements,
            >,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(move |cause: Cause<Self::Failure>| {
                if !cause.is_recoverable() || !cause.first_error().is_some_and(&predicate) {
                    return fail_once(cause);
                }
                match cause.into_error() {
                    Ok(error) => f(error).into_raw(),
                    Err(cause) => fail_once(cause),
                }
            })),
        )
    }

    /// Recovers from any cause, including interruption and defects.
    #[must_use]
    fn catch_cause<Next>(
        self,
        f: impl Fn(Cause<Self::Failure>) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Next::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Success = Self::Success, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw()
                .catch_cause(typed_cause(move |cause: Cause<Self::Failure>| f(cause).into_raw())),
        )
    }

    /// Recovers from the first defect, retaining typed failures otherwise.
    #[must_use]
    fn catch_defect<Next>(
        self,
        f: impl Fn(effect_rt::Defect) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<
                Success = Self::Success,
                Failure = Self::Failure,
                Requirements = Self::Requirements,
            >,
        Self::Scope: CombineScope<Next::Scope>,
    {
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(
                move |cause: Cause<Self::Failure>| match cause.first_defect().cloned() {
                    Some(defect) => f(defect).into_raw(),
                    None => fail_once(cause),
                },
            )),
        )
    }

    /// Runs an already-built fallback after a recoverable failure.
    #[must_use]
    fn or<Next>(
        self,
        that: Next,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Next::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Success = Self::Success, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        let raw = that.into_raw();
        self.catch(move |_| {
            Next::Scope::from_raw_unchecked::<Self::Success, Next::Failure, Self::Requirements>(
                raw.clone(),
            )
        })
    }

    /// Builds a fallback only after a recoverable failure, once per failing run.
    #[must_use]
    fn or_else<Next>(
        self,
        fallback: impl Fn() -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Next::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<Success = Self::Success, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    {
        self.catch(move |_| fallback())
    }

    /// Turns typed failures into defects carrying the original error.
    #[must_use]
    fn or_die<E2: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, E2, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().catch_cause(typed_cause(
            |cause: Cause<Self::Failure>| fail_once(reject_failures::<Self::Failure, E2>(cause)),
        )))
    }

    /// Returns typed failures as `Err`; defects and interruption still fail.
    #[must_use]
    fn result<E2: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<
        Result<Self::Success, Self::Failure>,
        E2,
        Self::Requirements,
    > {
        Self::Scope::from_raw_unchecked(self.into_raw().fold_cause(
            typed_cause(|cause: Cause<Self::Failure>| {
                if !cause.is_recoverable() {
                    return fail_once(reject_failures::<Self::Failure, E2>(cause));
                }
                match cause.into_error() {
                    Ok(error) => succeed_once(Err::<Self::Success, Self::Failure>(error)),
                    Err(cause) => fail_once(reject_failures::<Self::Failure, E2>(cause)),
                }
            }),
            typed(|value: Self::Success| succeed_once(Ok::<Self::Success, Self::Failure>(value))),
        ))
    }

    /// Returns `None` after a typed failure; defects and interruption still fail.
    #[must_use]
    fn option<E2: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Option<Self::Success>, E2, Self::Requirements> {
        self.result::<E2>().map(Result::ok)
    }

    /// Captures every outcome as a successful exit value.
    #[must_use]
    fn exit<E2: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<
        Exit<Self::Success, Self::Failure>,
        E2,
        Self::Requirements,
    > {
        Self::Scope::from_raw_unchecked(self.into_raw().fold_cause(
            typed_cause(|cause: Cause<Self::Failure>| {
                succeed_once(Exit::<Self::Success, Self::Failure>::Failure(cause))
            }),
            typed(|value: Self::Success| {
                succeed_once(Exit::<Self::Success, Self::Failure>::Success(value))
            }),
        ))
    }

    /// Swaps the success and recoverable failure channels.
    #[must_use]
    fn flip(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Failure, Self::Success, Self::Requirements>
    where
        Self::Success: Sync,
    {
        Self::Scope::from_raw_unchecked(self.into_raw().fold_cause(
            typed_cause(|cause: Cause<Self::Failure>| {
                if !cause.is_recoverable() {
                    return fail_once(reject_failures::<Self::Failure, Self::Success>(cause));
                }
                match cause.into_error() {
                    Ok(error) => succeed_once(error),
                    Err(cause) => fail_once(reject_failures::<Self::Failure, Self::Success>(cause)),
                }
            }),
            typed(|value: Self::Success| fail_once(Cause::fail(value))),
        ))
    }

    /// Discards success and recoverable failure, preserving defects and interruption.
    #[must_use]
    fn ignore<E2: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<(), E2, Self::Requirements> {
        self.result::<E2>().discard()
    }

    /// Exposes a whole failure cause in the recoverable channel.
    #[must_use]
    fn sandbox(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Cause<Self::Failure>, Self::Requirements>
    {
        Self::Scope::from_raw_unchecked(
            self.into_raw().catch_cause(typed_cause(|cause: Cause<Self::Failure>| {
                fail_once(Cause::fail(cause))
            })),
        )
    }

    /// Restores causes exposed by [`Effectful::sandbox`].
    #[must_use]
    fn unsandbox<E: Send + Sync + 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, E, Self::Requirements>
    where
        Self: Effectful<Failure = Cause<E>>,
    {
        Self::Scope::from_raw_unchecked(self.into_raw().catch_cause(typed_cause(
            |cause: Cause<Cause<E>>| {
                let (reasons, annotations) = cause.into_parts();
                let flat = reasons.into_iter().fold(
                    Cause::from_parts(Vec::new(), annotations),
                    |flat, reason| match reason {
                        crate::Reason::Fail(inner) => flat.combine(inner),
                        crate::Reason::Die(defect) => flat.combine(Cause::die(defect)),
                        crate::Reason::Interrupt { fiber_id } => {
                            flat.combine(Cause::interrupt(fiber_id))
                        }
                    },
                );
                fail_once(flat)
            },
        )))
    }

    /// Makes this region observe cooperative interruption.
    #[must_use]
    fn interruptible(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().interruptible())
    }

    /// Defers interruption until this region ends.
    #[must_use]
    fn uninterruptible(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().uninterruptible())
    }

    /// Returns on interruption while cleanup continues in the background.
    #[must_use]
    fn disconnect(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().disconnect())
    }

    /// Runs an uninterruptible finalizer however this computation ends.
    #[must_use]
    fn ensuring<Finalizer>(
        self,
        finalizer: Finalizer,
    ) -> <<Self::Scope as CombineScope<Finalizer::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Finalizer: Effectful<Failure = Infallible, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Finalizer::Scope>,
    {
        <Self::Scope as CombineScope<Finalizer::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().ensuring(finalizer.into_raw()),
        )
    }

    /// Runs an uninterruptible finalizer built from the exit.
    #[must_use]
    fn on_exit<Finalizer>(
        self,
        f: impl Fn(Exit<&Self::Success, &Self::Failure>) -> Finalizer + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Finalizer::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Finalizer: Effectful<Failure = Infallible, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Finalizer::Scope>,
    {
        <Self::Scope as CombineScope<Finalizer::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().on_exit(move |exit| {
                f(borrow_exit::<Self::Success, Self::Failure>(exit)).into_raw()
            }),
        )
    }

    /// Runs an uninterruptible finalizer only after failure.
    #[must_use]
    fn on_error<Finalizer>(
        self,
        f: impl Fn(&Cause<&Self::Failure>) -> Finalizer + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Finalizer::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Finalizer: Effectful<Failure = Infallible, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Finalizer::Scope>,
    {
        <Self::Scope as CombineScope<Finalizer::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().on_exit(move |exit| {
                match borrow_exit::<Self::Success, Self::Failure>(exit) {
                    Exit::Success(_) => RawEffect::unit(),
                    Exit::Failure(cause) => f(&cause).into_raw(),
                }
            }),
        )
    }

    /// Runs uninterruptible cleanup after interruption, with the interrupting fibers.
    #[must_use]
    fn on_interrupt<Finalizer>(
        self,
        f: impl Fn(&BTreeSet<FiberId>) -> Finalizer + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Finalizer::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Finalizer: Effectful<Failure = Infallible, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Finalizer::Scope>,
    {
        <Self::Scope as CombineScope<Finalizer::Scope>>::Combined::from_raw_unchecked(
            self.into_raw().on_exit(move |exit| match exit.cause() {
                Some(cause) if cause.has_interruption() => f(&cause.interruptors()).into_raw(),
                _ => RawEffect::unit(),
            }),
        )
    }

    /// Overrides a fiber reference for this computation and its children.
    #[must_use]
    fn locally<Ref: Reference>(
        self,
        value: Ref::Value,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        let value: Arc<dyn Any + Send + Sync> = Arc::new(value);
        Self::Scope::from_raw_unchecked(
            self.into_raw().locally(move |context| context.insert(Ref::ID, Arc::clone(&value))),
        )
    }

    /// Adds a structured log annotation for this computation and its children.
    #[must_use]
    fn annotate_logs(
        self,
        key: impl Into<String>,
        value: impl fmt::Display,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        let (key, value) = (key.into(), value.to_string());
        Self::Scope::from_raw_unchecked(self.into_raw().locally(move |context| {
            let mut annotations =
                reference_value::<crate::references::CurrentLogAnnotations>(context);
            annotations.insert(key.clone(), value.clone());
            context.insert(crate::references::CurrentLogAnnotations::ID, Arc::new(annotations))
        }))
    }

    /// Adds a log span whose elapsed time uses the fiber's clock.
    #[must_use]
    fn with_log_span(
        self,
        label: impl Into<Arc<str>>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        let label = label.into();
        Self::Scope::from_raw_unchecked(self.into_raw().locally(move |context| {
            let started = crate::LogSpan::new(
                Arc::clone(&label),
                effect_rt::references::clock(context).now(),
            );
            let enclosing =
                context.get_as::<Vec<crate::LogSpan>>(crate::references::CurrentLogSpans::ID);
            let enclosing = enclosing.as_deref().map_or(&[][..], Vec::as_slice);
            let spans: Vec<_> = std::iter::once(started).chain(enclosing.iter().cloned()).collect();
            context.insert(crate::references::CurrentLogSpans::ID, Arc::new(spans))
        }))
    }

    /// Retries recoverable failures with this schedule and the fiber's clock.
    #[must_use]
    fn retry<Out: Send + 'static>(
        self,
        schedule: Schedule<Out, Self::Failure, Self::Failure, Self::Requirements>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        let raw = self.into_raw();
        let result = schedule.to_step_with_sleep().into_raw().flat_map(typed(
            move |driver: crate::ScheduleDriver<
                Out,
                Self::Failure,
                Self::Failure,
                Self::Requirements,
            >| {
                crate::schedule::retrying(
                    Effect::<Self::Success, Self::Failure, Self::Requirements>::from_raw_unchecked(
                        raw.clone(),
                    ),
                    driver,
                )
                .into_raw()
            },
        ));
        Self::Scope::from_raw_unchecked(result)
    }

    /// Retries at most `times` times after the initial attempt.
    #[must_use]
    fn retry_n(
        self,
        times: usize,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        self.retry(Schedule::recurs(times))
    }

    /// Repeats successes until the schedule stops, returning its final output.
    #[must_use]
    fn repeat<Out: Send + 'static>(
        self,
        schedule: Schedule<Out, Self::Success, Self::Failure, Self::Requirements>,
    ) -> <Self::Scope as ScopeKind>::Output<Out, Self::Failure, Self::Requirements> {
        let raw = self.into_raw();
        Self::Scope::from_raw_unchecked(schedule.to_step_with_sleep().into_raw().flat_map(typed(
            move |driver: crate::ScheduleDriver<
                Out,
                Self::Success,
                Self::Failure,
                Self::Requirements,
            >| {
                crate::schedule::repeating(
                    Effect::<Self::Success, Self::Failure, Self::Requirements>::from_raw_unchecked(
                        raw.clone(),
                    ),
                    driver,
                    |_, output| output,
                )
                .into_raw()
            },
        )))
    }

    /// Repeats `times` times after the initial success, retaining the last value.
    #[must_use]
    fn repeat_n(
        self,
        times: usize,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements> {
        let raw = self.into_raw();
        Self::Scope::from_raw_unchecked(Schedule::<usize, Self::Success, Self::Failure, Self::Requirements>::recurs(times).to_step_with_sleep().into_raw().flat_map(typed(move |driver: crate::ScheduleDriver<usize, Self::Success, Self::Failure, Self::Requirements>| crate::schedule::repeating(Effect::<Self::Success, Self::Failure, Self::Requirements>::from_raw_unchecked(raw.clone()), driver, |last, _| last).into_raw())))
    }

    /// Interrupts this computation on expiry and fails with a fresh timeout error.
    #[must_use]
    fn timeout(
        self,
        duration: Duration,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements>
    where
        Self::Failure: From<TimeoutError>,
    {
        Self::Scope::from_raw_unchecked(self.timeout_opt(duration).into_raw().flat_map(typed(
            |finished: Option<Self::Success>| match finished {
                Some(value) => succeed_once(value),
                None => RawEffect::from_fn(|| {
                    RawExit::fail(effect_rt::Failure::new(Self::Failure::from(TimeoutError)))
                }),
            },
        )))
    }

    /// Interrupts this computation on expiry and succeeds with `None`.
    #[must_use]
    fn timeout_opt(
        self,
        duration: Duration,
    ) -> <Self::Scope as ScopeKind>::Output<Option<Self::Success>, Self::Failure, Self::Requirements>
    {
        let finished = self.map(Some).into_raw();
        let expired = RawEffect::sleep(duration).zip_right(RawEffect::from_fn(|| {
            RawExit::Success(RawValue::owned(None::<Self::Success>))
        }));
        Self::Scope::from_raw_unchecked(RawEffect::race_first([finished, expired]))
    }

    /// Builds a fallback only when the deadline expires, preserving either scope requirement.
    #[must_use]
    fn timeout_or_else<Next>(
        self,
        duration: Duration,
        fallback: impl Fn() -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Self::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Next: Effectful<
                Success = Self::Success,
                Failure = Self::Failure,
                Requirements = Self::Requirements,
            >,
        Self::Scope: CombineScope<Next::Scope>,
    {
        let timed = self.timeout_opt(duration).into_raw();
        <Self::Scope as CombineScope<Next::Scope>>::Combined::from_raw_unchecked(timed.flat_map(
            typed(move |finished: Option<Self::Success>| match finished {
                Some(value) => succeed_once(value),
                None => fallback().into_raw(),
            }),
        ))
    }

    /// Runs an effect requiring nothing in any environment.
    #[must_use]
    fn widen<R: 'static>(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, R>
    where
        Self: Effectful<Requirements = NoRequirements>,
    {
        Self::Scope::from_raw_unchecked(self.into_raw())
    }

    /// Provides a whole context, retaining this computation's scope requirement.
    #[must_use]
    fn provide_context(
        self,
        context: Context<Self::Requirements>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, NoRequirements> {
        Self::Scope::from_raw_unchecked(self.into_raw().provide_context(context.into_raw()))
    }

    /// Provides a value service, eliminating its single-service environment.
    #[must_use]
    fn provide_service<S: Service>(
        self,
        service: S,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, NoRequirements>
    where
        Self: Effectful<Requirements = Single<S>>,
    {
        self.provide_service_arc(Arc::new(service))
    }

    /// Provides a shared service, including a trait object.
    #[must_use]
    fn provide_service_arc<S: Service + ?Sized>(
        self,
        service: Arc<S>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, NoRequirements>
    where
        Self: Effectful<Requirements = Single<S>>,
    {
        let service = service_entry(service);
        Self::Scope::from_raw_unchecked(
            self.into_raw().locally(move |context| context.insert(S::ID, Arc::clone(&service))),
        )
    }

    /// Builds and provides a layer with ambient memoization, releasing its resources afterward.
    #[must_use]
    fn provide<In: 'static>(
        self,
        layer: Layer<Self::Requirements, Self::Failure, In>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, In>
    where
        Self::Failure: Clone,
    {
        Self::Scope::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.into_raw(),
            ambient_memo,
            |cause| fail_once(cause_from_shared_raw::<Self::Failure>(cause)),
        ))
    }

    /// Builds and provides a layer with a fresh memo map.
    #[must_use]
    fn provide_local<In: 'static>(
        self,
        layer: Layer<Self::Requirements, Self::Failure, In>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, In>
    where
        Self::Failure: Clone,
    {
        Self::Scope::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.into_raw(),
            |_| effect_rt::MemoMap::new(),
            |cause| fail_once(cause_from_shared_raw::<Self::Failure>(cause)),
        ))
    }

    /// Converts layer failures into this computation's failure channel.
    #[must_use]
    fn provide_with_error<LayerE, In: 'static>(
        self,
        layer: Layer<Self::Requirements, LayerE, In>,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, In>
    where
        Self::Failure: From<LayerE>,
        LayerE: Clone + Send + Sync + 'static,
    {
        Self::Scope::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.into_raw(),
            ambient_memo,
            |cause| {
                fail_once(cause_from_shared_raw::<LayerE>(cause).map_error(Self::Failure::from))
            },
        ))
    }

    /// Starts a supervised child; only unscoped computations may escape into a fiber.
    fn fork_child<E2: Send + Sync + 'static>(
        self,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        self.fork_child_with(ForkOptions::new())
    }

    /// Starts a supervised child with explicit fork options.
    fn fork_child_with<E2: Send + Sync + 'static>(
        self,
        options: ForkOptions,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        Effect::from_raw_unchecked(typed_fiber::<Self::Success, Self::Failure>(
            self.into_raw().fork(options),
        ))
    }

    /// Starts a detached fiber that may outlive its parent.
    fn fork_detached<E2: Send + Sync + 'static>(
        self,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        self.fork_detached_with(ForkOptions::new())
    }

    /// Starts a detached fiber with explicit fork options.
    fn fork_detached_with<E2: Send + Sync + 'static>(
        self,
        options: ForkOptions,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        Effect::from_raw_unchecked(typed_fiber::<Self::Success, Self::Failure>(
            self.into_raw().fork_daemon(options),
        ))
    }

    /// Starts a fiber interrupted when the current scope closes.
    fn fork_scoped<E2: Send + Sync + 'static>(
        self,
    ) -> ScopedEffect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        self.fork_scoped_with(ForkOptions::new())
    }

    /// Starts a scope-owned fiber with explicit fork options.
    fn fork_scoped_with<E2: Send + Sync + 'static>(
        self,
        options: ForkOptions,
    ) -> ScopedEffect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        let raw = self.into_raw();
        ScopedEffect::from_raw_unchecked(current_scope(move |scope| {
            typed_fiber::<Self::Success, Self::Failure>(
                raw.clone().fork_in(scope.as_raw().clone(), options),
            )
        }))
    }

    /// Starts a fiber owned by an explicitly supplied scope.
    fn fork_in<E2: Send + Sync + 'static>(
        self,
        scope: &Scope,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        self.fork_in_with(scope, ForkOptions::new())
    }

    /// Starts a fiber in a supplied scope with explicit options.
    fn fork_in_with<E2: Send + Sync + 'static>(
        self,
        scope: &Scope,
        options: ForkOptions,
    ) -> Effect<Fiber<Self::Success, Self::Failure>, E2, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
    {
        Effect::from_raw_unchecked(typed_fiber::<Self::Success, Self::Failure>(
            self.into_raw().fork_in(scope.as_raw().clone(), options),
        ))
    }

    /// Races unscoped computations for first success and interrupts the loser.
    fn race<Next>(self, that: Next) -> Effect<Self::Success, Self::Failure, Self::Requirements>
    where
        Self: Effectful<Scope = Unscoped>,
        Next: Effectful<
                Success = Self::Success,
                Failure = Self::Failure,
                Requirements = Self::Requirements,
                Scope = Unscoped,
            >,
    {
        Effect::from_raw_unchecked(RawEffect::race_all([self.into_raw(), that.into_raw()]))
    }
}

impl<A: Send + 'static, E: Send + Sync + 'static, R: 'static> Effectful for Effect<A, E, R> {
    type Success = A;
    type Failure = E;
    type Requirements = R;
    type Scope = Unscoped;
    fn into_effect(self) -> Self {
        self
    }
}

impl<A: Send + 'static, E: Send + Sync + 'static, R: 'static> Effectful for ScopedEffect<A, E, R> {
    type Success = A;
    type Failure = E;
    type Requirements = R;
    type Scope = crate::Scoped;
    fn into_effect(self) -> Self {
        self
    }
}
