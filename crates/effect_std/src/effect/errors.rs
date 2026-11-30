use std::any::type_name;

use effect_rt::Defect;

use crate::cause::{Cause, Reason};
use crate::convert::{fail_once, succeed_once, typed, typed_cause};
use crate::effect::Effect;
use crate::exit::Exit;

/// The cause with each typed failure turned into a defect carrying it, for a cause that typed
/// recovery does not handle but whose failure type changes.
pub(crate) fn reject_failures<E: Send + Sync + 'static, E2>(cause: Cause<E>) -> Cause<E2> {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            Reason::Fail(error) => Reason::Die(
                Defect::new(format!(
                    "an unrecovered failure of type `{}` accompanied a defect",
                    type_name::<E>()
                ))
                .and_payload(error),
            ),
            Reason::Die(defect) => Reason::Die(defect),
            Reason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id },
        })
        .collect();
    Cause::from_parts(reasons, annotations)
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Transforms every typed failure with `f`.
    #[must_use]
    pub fn map_error<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> E2 + Send + Sync + 'static,
    ) -> Effect<A, E2, R> {
        Effect::from_raw_unchecked(
            self.raw
                .catch_cause(typed_cause(move |cause: Cause<E>| fail_once(cause.map_error(&f)))),
        )
    }

    /// Recovers from a typed failure with the effect `f` builds from the first error.
    ///
    /// Causes with a defect bypass `f`; their typed failures become defects, since the result
    /// fails with `E2`.
    #[must_use]
    pub fn catch<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> Effect<A, E2, R> + Send + Sync + 'static,
    ) -> Effect<A, E2, R> {
        Effect::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            if !cause.is_recoverable() {
                return fail_once(reject_failures::<E, E2>(cause));
            }
            match cause.into_error() {
                Ok(error) => f(error).raw,
                Err(cause) => fail_once(reject_failures::<E, E2>(cause)),
            }
        })))
    }

    /// Recovers with `f` from a typed failure whose first error satisfies `predicate`.
    #[must_use]
    pub fn catch_if(
        self,
        predicate: impl Fn(&E) -> bool + Send + Sync + 'static,
        f: impl Fn(E) -> Self + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            let handled =
                cause.is_recoverable() && cause.find_error_option().is_some_and(&predicate);
            if !handled {
                return fail_once(cause);
            }
            match cause.into_error() {
                Ok(error) => f(error).raw,
                Err(cause) => fail_once(cause),
            }
        })))
    }

    /// Recovers from any failure, including defects and interruption, with the effect `f` builds
    /// from the cause.
    #[must_use]
    pub fn catch_cause<E2>(
        self,
        f: impl Fn(Cause<E>) -> Effect<A, E2, R> + Send + Sync + 'static,
    ) -> Effect<A, E2, R> {
        Effect::from_raw_unchecked(
            self.raw.catch_cause(typed_cause(move |cause: Cause<E>| f(cause).raw)),
        )
    }

    /// Recovers from a failure with a defect with the effect `f` builds from the first defect.
    #[must_use]
    pub fn catch_defect(self, f: impl Fn(Defect) -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            let defect = cause.defects().next().cloned();
            match defect {
                Some(defect) => f(defect).raw,
                None => fail_once(cause),
            }
        })))
    }

    /// Runs `that` instead after a typed failure.
    #[must_use]
    pub fn or_else<E2: Send + Sync + 'static>(self, that: Effect<A, E2, R>) -> Effect<A, E2, R> {
        self.catch(move |_| that.clone())
    }

    /// Turns typed failures into defects carrying the error, so the effect cannot fail.
    #[must_use]
    pub fn or_die<E2: Send + Sync + 'static>(self) -> Effect<A, E2, R> {
        Effect::from_raw_unchecked(
            self.raw.catch_cause(typed_cause(|cause: Cause<E>| {
                fail_once(reject_failures::<E, ()>(cause))
            })),
        )
    }

    /// Succeeds with `Ok` of the value or `Err` of a typed failure; defects and interruption
    /// still fail.
    #[must_use]
    pub fn either<E2: Send + Sync + 'static>(self) -> Effect<Result<A, E>, E2, R> {
        Effect::from_raw_unchecked(self.raw.fold_cause(
            typed_cause(|cause: Cause<E>| {
                if !cause.is_recoverable() {
                    return fail_once(reject_failures::<E, ()>(cause));
                }
                match cause.into_error() {
                    Ok(error) => succeed_once(Err::<A, E>(error)),
                    Err(cause) => fail_once(reject_failures::<E, ()>(cause)),
                }
            }),
            typed(|value: A| succeed_once(Ok::<A, E>(value))),
        ))
    }

    /// Succeeds with `Some` of the value, or `None` after a typed failure.
    #[must_use]
    pub fn option<E2: Send + Sync + 'static>(self) -> Effect<Option<A>, E2, R> {
        self.either::<E2>().map(Result::ok)
    }

    /// Succeeds with the effect's [`Exit`], whatever it was.
    #[must_use]
    pub fn exit<E2: Send + Sync + 'static>(self) -> Effect<Exit<A, E>, E2, R> {
        Effect::from_raw_unchecked(self.raw.fold_cause(
            typed_cause(|cause: Cause<E>| succeed_once(Exit::<A, E>::Failure(cause))),
            typed(|value: A| succeed_once(Exit::<A, E>::Success(value))),
        ))
    }

    /// Swaps the success and the typed failure.
    #[must_use]
    pub fn flip(self) -> Effect<E, A, R>
    where
        A: Sync,
    {
        Effect::from_raw_unchecked(self.raw.fold_cause(
            typed_cause(|cause: Cause<E>| {
                if !cause.is_recoverable() {
                    return fail_once(reject_failures::<E, A>(cause));
                }
                match cause.into_error() {
                    Ok(error) => succeed_once(error),
                    Err(cause) => fail_once(reject_failures::<E, A>(cause)),
                }
            }),
            typed(|value: A| fail_once(Cause::fail(value))),
        ))
    }

    /// Discards the value and any typed failure; defects and interruption still fail.
    #[must_use]
    pub fn ignore<E2: Send + Sync + 'static>(self) -> Effect<(), E2, R> {
        self.either::<E2>().as_void()
    }

    /// Exposes the whole cause of a failure as the typed failure.
    #[must_use]
    pub fn sandbox(self) -> Effect<A, Cause<E>, R> {
        Effect::from_raw_unchecked(
            self.raw.catch_cause(typed_cause(|cause: Cause<E>| fail_once(Cause::fail(cause)))),
        )
    }
}

impl<A, E, R> Effect<A, Cause<E>, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    /// Reverses [`Effect::sandbox`]: a typed failure that is a cause becomes the cause itself.
    #[must_use]
    pub fn unsandbox(self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.catch_cause(typed_cause(|cause: Cause<Cause<E>>| {
            let (reasons, annotations) = cause.into_parts();
            let flattened = reasons.into_iter().fold(
                Cause::from_parts(Vec::new(), annotations),
                |flat, reason| match reason {
                    Reason::Fail(inner) => flat.combine(inner),
                    Reason::Die(defect) => flat.combine(Cause::die(defect)),
                    Reason::Interrupt { fiber_id } => flat.combine(Cause::interrupt(fiber_id)),
                },
            );
            fail_once(flattened)
        })))
    }
}
