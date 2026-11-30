use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{GenSlot, RawContext, RawEffect, RawExit, RawFailure, RawFiber, RawValue};

use crate::cause::Cause;
use crate::convert::{fail_once, succeed_once, typed, typed_cause};
use crate::effect::{Effect, Variance};
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::generator::YieldEffect;
use crate::requirements::{Has, Service};
use crate::scope::{Scope, erased_exit};

mod resources;

/// An effect that additionally requires a [`Scope`] for the resources it acquires.
///
/// The scope requirement is orthogonal to `R`: [`Effect::scoped`] opens a scope, runs the scoped
/// effect, and closes the scope with its exit, leaving every service requirement of `R` in
/// place. Any [`Effect`] converts into a `ScopedEffect` with `From`.
pub struct ScopedEffect<A, E = Infallible, R = crate::NoRequirements> {
    raw: RawEffect,
    _marker: Variance<A, E, R>,
}

impl<A, E, R> ScopedEffect<A, E, R> {
    pub(crate) fn from_raw_unchecked(raw: RawEffect) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The erased effect; it reads its scope from the `effect/Scope` service.
    #[must_use]
    pub fn into_raw(self) -> RawEffect {
        self.raw
    }
}

impl<A, E, R> From<Effect<A, E, R>> for ScopedEffect<A, E, R> {
    fn from(effect: Effect<A, E, R>) -> Self {
        Self::from_raw_unchecked(effect.into_raw())
    }
}

impl<A, E, R> ScopedEffect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs the scoped effect with what it acquires added to `scope`, which stays open after the
    /// effect ends: closing it is up to the caller.
    #[must_use]
    pub fn provide_scope(self, scope: &Scope) -> Effect<A, E, R> {
        let context = RawContext::empty().insert(Scope::ID, scope.clone().into_context_entry());
        Effect::from_raw_unchecked(self.raw.provide_context(context))
    }

    /// Transforms the success value with `f`.
    #[must_use]
    pub fn map<B: Send + 'static>(
        self,
        f: impl Fn(A) -> B + Send + Sync + 'static,
    ) -> ScopedEffect<B, E, R> {
        ScopedEffect::from_raw_unchecked(
            self.raw.flat_map(typed(move |value: A| succeed_once(f(value)))),
        )
    }

    /// Runs `self`, then the scoped effect `f` builds from its value, in the same scope.
    #[must_use]
    pub fn flat_map<B: Send + 'static>(
        self,
        f: impl Fn(A) -> ScopedEffect<B, E, R> + Send + Sync + 'static,
    ) -> ScopedEffect<B, E, R> {
        ScopedEffect::from_raw_unchecked(self.raw.flat_map(typed(move |value: A| f(value).raw)))
    }

    /// Runs `self`, then `that`, keeping the value of `that`.
    #[must_use]
    pub fn zip_right<B>(self, that: ScopedEffect<B, E, R>) -> ScopedEffect<B, E, R> {
        ScopedEffect::from_raw_unchecked(self.raw.zip_right(that.raw))
    }

    /// Transforms every typed failure with `f`.
    #[must_use]
    pub fn map_error<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> E2 + Send + Sync + 'static,
    ) -> ScopedEffect<A, E2, R> {
        ScopedEffect::from_raw_unchecked(
            self.raw
                .catch_cause(typed_cause(move |cause: Cause<E>| fail_once(cause.map_error(&f)))),
        )
    }

    /// Builds a scoped effect from sequential Rust code, as [`Effect::generator`] does; the
    /// [`ScopedYielder`] also yields scoped effects, which acquire into the same scope.
    #[must_use]
    pub fn generator<F, Fut>(f: F) -> Self
    where
        F: Fn(ScopedYielder<E, R>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<A, E>> + Send + 'static,
    {
        Self::from_raw_unchecked(RawEffect::generator(move |slot| {
            let body = f(ScopedYielder { slot, _marker: PhantomData });
            async move {
                match body.await {
                    Ok(value) => RawExit::Success(RawValue::owned(value)),
                    Err(error) => RawExit::fail(RawFailure::new(error)),
                }
            }
        }))
    }
}

impl<E, R> ScopedEffect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Succeeds with the scope the effect runs in.
    #[must_use]
    pub fn scope() -> ScopedEffect<Scope, E, R> {
        ScopedEffect::from_raw_unchecked(current_scope(succeed_once))
    }

    /// Registers `finalizer` on the current scope; it runs with this fiber's context when the
    /// scope closes.
    #[must_use]
    pub fn add_finalizer<X>(finalizer: Effect<X, Infallible, R>) -> Self {
        let finalizer = finalizer.into_raw();
        Self::add_finalizer_exit(move |_| {
            Effect::<X, Infallible, R>::from_raw_unchecked(finalizer.clone())
        })
    }

    /// Registers the finalizer `f` builds from how the scope closed; it runs with this fiber's
    /// context.
    #[must_use]
    pub fn add_finalizer_exit<X>(
        f: impl Fn(&Exit<(), ()>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        Self::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            let (f, context) = (Arc::clone(&f), fiber.context());
            current_scope(move |scope| {
                let (f, context) = (Arc::clone(&f), context.clone());
                scope
                    .add_finalizer_raw::<E, R>(move |exit| {
                        f(&erased_exit(exit)).into_raw().provide_context(context.clone())
                    })
                    .into_raw()
            })
        }))
    }
}

/// Runs `next` with the current scope, or dies when the context has none.
pub(crate) fn current_scope(
    next: impl Fn(Scope) -> RawEffect + Send + Sync + 'static,
) -> RawEffect {
    RawEffect::with_fiber(move |fiber| match fiber.context().get_as::<Scope>(Scope::ID) {
        Some(scope) => next(Scope::clone(&scope)),
        None => RawEffect::die(effect_rt::Defect::new("a scoped effect ran without a scope")),
    })
}

/// Types the `Arc<RawFiber>` that `raw` succeeds with as a [`Fiber<A, E>`].
pub(crate) fn typed_fiber<A: 'static, E: 'static>(raw: RawEffect) -> RawEffect {
    raw.flat_map(typed(|fiber: Arc<RawFiber>| succeed_once(Fiber::<A, E>::from_raw(fiber))))
}

impl<A, E, R> Clone for ScopedEffect<A, E, R> {
    fn clone(&self) -> Self {
        Self::from_raw_unchecked(self.raw.clone())
    }
}

impl<A, E, R> fmt::Debug for ScopedEffect<A, E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ScopedEffect").field(&self.raw).finish()
    }
}

/// Runs effects and scoped effects from inside a [`ScopedEffect::generator`].
pub struct ScopedYielder<E, R> {
    slot: GenSlot,
    _marker: PhantomData<fn(&R) -> E>,
}

impl<E, R> ScopedYielder<E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs `effect` and resumes with its value.
    pub fn run<A: Send + 'static>(&self, effect: Effect<A, E, R>) -> YieldEffect<A> {
        YieldEffect::new(self.slot.yield_effect(effect.into_raw()))
    }

    /// Runs `scoped` in the generator's scope and resumes with its value.
    pub fn scoped<A: Send + 'static>(&self, scoped: ScopedEffect<A, E, R>) -> YieldEffect<A> {
        YieldEffect::new(self.slot.yield_effect(scoped.raw))
    }

    /// Resumes with the service `S` from the environment.
    pub fn service<S: Service>(&self) -> YieldEffect<Arc<S>>
    where
        R: Has<S>,
    {
        self.run(Effect::<(), E, R>::service::<S>())
    }
}

impl<E, R> fmt::Debug for ScopedYielder<E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedYielder").finish_non_exhaustive()
    }
}
