use std::sync::Arc;
use std::time::Duration;

use effect_rt::{Concurrency, RawEffect, RawValue};

use crate::cause::Cause;
use crate::context::Context;
use crate::convert::{fail_once, succeed_once, typed, typed_cause};
use crate::effect::Effect;
use crate::observability::traced;
use crate::requirements::{NoRequirements, Service, Single};

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Transforms the success value with `f`.
    #[must_use]
    pub fn map<B: Send + 'static>(
        self,
        f: impl Fn(A) -> B + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        Effect::from_raw_unchecked(self.raw.flat_map(typed(move |value: A| succeed_once(f(value)))))
    }

    /// Replaces the success value with `value`.
    #[must_use]
    pub fn as_value<B: Clone + Send + Sync + 'static>(self, value: B) -> Effect<B, E, R> {
        self.map(move |_| value.clone())
    }

    /// Discards the success value.
    #[must_use]
    pub fn as_void(self) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.map(|_| RawValue::unit()))
    }

    /// Runs `self`, then the effect `f` builds from its value.
    #[must_use]
    pub fn flat_map<B: Send + 'static>(
        self,
        f: impl Fn(A) -> Effect<B, E, R> + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        Effect::from_raw_unchecked(self.raw.flat_map(typed(move |value: A| f(value).raw)))
    }

    /// Runs `self`, then applies the fallible `f` to its value, as [`Result::and_then`] does.
    #[must_use]
    pub fn and_then<B: Send + 'static>(
        self,
        f: impl Fn(A) -> Result<B, E> + Send + Sync + 'static,
    ) -> Effect<B, E, R> {
        Effect::from_raw_unchecked(self.raw.flat_map(typed(move |value: A| match f(value) {
            Ok(value) => succeed_once(value),
            Err(error) => fail_once(Cause::fail(error)),
        })))
    }

    /// Runs the effect `f` builds from a reference to the value, then succeeds with the value.
    #[must_use]
    pub fn tap<X>(self, f: impl Fn(&A) -> Effect<X, E, R> + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(
            self.raw.flat_map(typed(move |value: A| f(&value).raw.zip_right(succeed_once(value)))),
        )
    }

    /// On a recoverable failure, runs the effect `f` builds from the first error, then fails as
    /// before.
    #[must_use]
    pub fn tap_error<X>(self, f: impl Fn(&E) -> Effect<X, E, R> + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            let tapped = if cause.is_recoverable() {
                cause.find_error_option().map(|error| f(error).raw)
            } else {
                None
            };
            match tapped {
                Some(tapped) => tapped.zip_right(fail_once(cause)),
                None => fail_once(cause),
            }
        })))
    }

    /// On any failure, runs the effect `f` builds from the cause, then fails as before.
    #[must_use]
    pub fn tap_cause<X>(
        self,
        f: impl Fn(&Cause<E>) -> Effect<X, E, R> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            f(&cause).raw.zip_right(fail_once(cause))
        })))
    }

    /// On a failure with a defect, runs the effect `f` builds from the first defect, then fails as
    /// before.
    #[must_use]
    pub fn tap_defect<X>(
        self,
        f: impl Fn(&effect_rt::Defect) -> Effect<X, E, R> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(self.raw.catch_cause(typed_cause(move |cause: Cause<E>| {
            let tapped = cause.defects().next().map(|defect| f(defect).raw);
            match tapped {
                Some(tapped) => tapped.zip_right(fail_once(cause)),
                None => fail_once(cause),
            }
        })))
    }

    /// Runs `self`, then `that`, succeeding with both values.
    #[must_use]
    pub fn zip<B: Send + 'static>(self, that: Effect<B, E, R>) -> Effect<(A, B), E, R> {
        Effect::from_raw_unchecked(both(self.raw, that.raw).flat_map(typed(
            |(left, right): (RawValue, RawValue)| match (left.take::<A>(), right.take::<B>()) {
                (Ok(left), Ok(right)) => succeed_once((left, right)),
                (Err(defect), _) | (_, Err(defect)) => RawEffect::die(defect),
            },
        )))
    }

    /// Runs `self`, then `that`, keeping the value of `self`.
    #[must_use]
    pub fn zip_left<B>(self, that: Effect<B, E, R>) -> Self {
        Self::from_raw_unchecked(self.raw.flat_map(move |value| {
            that.raw.clone().zip_right(RawEffect::once(effect_rt::RawExit::Success(value)))
        }))
    }

    /// Runs `self`, then `that`, keeping the value of `that`.
    #[must_use]
    pub fn zip_right<B>(self, that: Effect<B, E, R>) -> Effect<B, E, R> {
        Effect::from_raw_unchecked(self.raw.zip_right(that.raw))
    }

    /// Waits for `duration`, then runs `self`.
    #[must_use]
    pub fn delay(self, duration: Duration) -> Self {
        Self::from_raw_unchecked(RawEffect::sleep(duration).zip_right(self.raw))
    }

    /// Runs `self` inside the span `name`; failures passing out of it record the span, and the
    /// fiber's [`Tracer`](crate::Tracer) sees the span start and end.
    #[must_use]
    pub fn with_span(self, name: impl Into<Arc<str>>) -> Self {
        Self::from_raw_unchecked(traced(self.raw, name.into()))
    }
}

impl<A, E, R> Effect<Effect<A, E, R>, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs the effect this effect succeeds with.
    #[must_use]
    pub fn flatten(self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.flat_map(typed(|inner: Effect<A, E, R>| inner.raw)))
    }
}

impl<A, E> Effect<A, E, NoRequirements> {
    /// The same effect in any environment: an effect that requires nothing runs anywhere.
    #[must_use]
    pub fn widen<R>(self) -> Effect<A, E, R> {
        self.retype()
    }
}

impl<A, E, R> Effect<A, E, R> {
    /// The same effect in the environment `NewR`, which `proof` shows provides every service
    /// `R` requires. The proof is never called: building an `R` needs a
    /// [`ServiceWitness`](crate::ServiceWitness) for each of its services, which only an
    /// environment providing them can hand out.
    #[must_use]
    pub fn contramap_env<NewR>(self, _proof: impl Fn(&NewR) -> R) -> Effect<A, E, NewR> {
        self.retype()
    }
}

impl<A, E, S: Service> Effect<A, E, Single<S>> {
    /// Provides `service`, eliminating the requirement for it.
    #[must_use]
    pub fn provide_service(self, service: S) -> Effect<A, E, NoRequirements> {
        let service = Arc::new(service);
        Effect::from_raw_unchecked(
            self.raw.locally(move |context| context.insert(S::ID, Arc::clone(&service) as _)),
        )
    }
}

impl<A, E, R> Effect<A, E, R> {
    /// Provides every service `context` holds, eliminating the requirements of `R`.
    #[must_use]
    pub fn provide_context(self, context: Context<R>) -> Effect<A, E, NoRequirements> {
        Effect::from_raw_unchecked(self.raw.provide_context(context.into_raw()))
    }
}

/// Runs `left`, then `right`, succeeding with both raw values.
fn both(left: RawEffect, right: RawEffect) -> RawEffect {
    RawEffect::all(vec![left, right], Concurrency::Sequential).flat_map(typed(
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
