use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{
    Context as RawContext, Effect as RawEffect, Exit as RawExit, Failure as RawFailure,
    Fiber as RawFiber, GenSlot, Value as RawValue,
};

use crate::convert::{succeed_once, typed};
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
///
/// [`Effectful`](crate::Effectful) supplies the same combinators as for unscoped effects.
/// Mixed sequencing promotes to `ScopedEffect`; mapping, recovery, retries, timeouts, and
/// service provision never remove the scope requirement. Explicitly use [`Effect::scoped`]
/// or [`ScopedEffect::provide_scope`] before running.
#[must_use = "scoped effects do nothing until run inside a scope"]
pub struct ScopedEffect<A, E = Infallible, R = crate::NoRequirements> {
    raw: RawEffect,
    _marker: Variance<A, E, R>,
}

impl<A, E, R> ScopedEffect<A, E, R> {
    pub(crate) fn from_raw_unchecked(raw: RawEffect) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The erased effect; it reads its scope from the `effect/Scope` service.
    pub fn into_raw(self) -> RawEffect {
        self.raw
    }

    /// Borrows the erased computation for runtime interop.
    #[must_use = "the returned runtime computation is borrowed for interop"]
    pub fn as_raw(&self) -> &RawEffect {
        &self.raw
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
    /// Checks erased successes and failures while retaining the enclosing scope requirement.
    pub fn from_raw(raw: RawEffect) -> Self {
        Self::from_raw_unchecked(Effect::<A, E, R>::from_raw(raw).into_raw())
    }

    /// Runs the scoped effect with what it acquires added to `scope`, which stays open after the
    /// effect ends: closing it is up to the caller.
    pub fn provide_scope(self, scope: &Scope) -> Effect<A, E, R> {
        let context = RawContext::empty().insert(Scope::ID, scope.clone().into_context_entry());
        Effect::from_raw_unchecked(self.raw.provide_context(context))
    }

    /// Builds a scoped effect from sequential Rust code, as [`Effect::generator`] does; the
    /// [`ScopedYielder`] also yields scoped effects, which acquire into the same scope.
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
    pub fn scope() -> ScopedEffect<Scope, E, R> {
        ScopedEffect::from_raw_unchecked(current_scope(succeed_once))
    }

    /// Registers `finalizer` on the current scope; it runs with this fiber's context when the
    /// scope closes.
    pub fn add_finalizer<X>(finalizer: Effect<X, Infallible, R>) -> Self {
        let finalizer = finalizer.into_raw();
        Self::add_finalizer_exit(move |_| {
            Effect::<X, Infallible, R>::from_raw_unchecked(finalizer.clone())
        })
    }

    /// Registers the finalizer `f` builds from how the scope closed; it runs with this fiber's
    /// context.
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
    RawEffect::with_fiber(move |fiber| match Scope::from_context(&fiber.context()) {
        Some(scope) => next(scope),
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
    pub fn run<Eff: crate::Effectful<Failure = E, Requirements = R>>(
        &self,
        effect: Eff,
    ) -> YieldEffect<Eff::Success> {
        YieldEffect::new(self.slot.yield_effect(effect.into_raw()))
    }

    /// Runs `scoped` in the generator's scope and resumes with its value.
    pub fn scoped<Eff: crate::Effectful<Failure = E, Requirements = R, Scope = crate::Scoped>>(
        &self,
        scoped: Eff,
    ) -> YieldEffect<Eff::Success> {
        YieldEffect::new(self.slot.yield_effect(scoped.into_raw()))
    }

    /// Resumes with the service `S` from the environment.
    pub fn service<S: Service + ?Sized>(&self) -> YieldEffect<Arc<S>>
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
