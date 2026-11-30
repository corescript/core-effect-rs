use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{
    ExecutionStrategy, ForkOptions, GenSlot, RawEffect, RawExit, RawFailure, RawFiber, RawValue,
};

use crate::cause::Cause;
use crate::convert::{fail_once, succeed_once, typed, typed_cause};
use crate::effect::{Effect, Variance};
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::generator::YieldEffect;
use crate::requirements::{Has, Service};
use crate::scope::{CloseableScope, Scope, erased_exit};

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
fn current_scope(next: impl Fn(Scope) -> RawEffect + Send + Sync + 'static) -> RawEffect {
    RawEffect::with_fiber(move |fiber| match fiber.context().get_as::<Scope>(Scope::ID) {
        Some(scope) => next(Scope::clone(&scope)),
        None => RawEffect::die(effect_rt::Defect::new("a scoped effect ran without a scope")),
    })
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Opens a scope, runs `scoped` in it, and closes the scope with its exit, releasing what it
    /// acquired; the result keeps every requirement of `R`.
    #[must_use]
    pub fn scoped(scoped: ScopedEffect<A, E, R>) -> Self {
        Self::scoped_with(move |scope| {
            Self::from_raw_unchecked(
                scoped.raw.clone().provide_context(
                    effect_rt::RawContext::empty()
                        .insert(Scope::ID, scope.clone().into_context_entry()),
                ),
            )
        })
    }

    /// Opens a scope, runs the effect `f` builds from it, and closes the scope with its exit.
    #[must_use]
    pub fn scoped_with(f: impl Fn(&Scope) -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::suspend(move || {
            let closeable = CloseableScope::new(ExecutionStrategy::Sequential);
            let body = f(&closeable.as_scope()).into_raw();
            body.on_exit(move |exit| closeable.close_raw(exit))
        }))
    }

    /// Acquires a resource uninterruptibly and registers `release` on the current scope; release
    /// receives a clone of the resource and how the scope closed. Resources that are not `Clone`
    /// can be acquired as an `Arc`.
    #[must_use]
    pub fn acquire_release<X>(
        acquire: Self,
        release: impl Fn(A, &Exit<(), ()>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> ScopedEffect<A, E, R>
    where
        A: Clone + Sync,
    {
        let release = Arc::new(release);
        let raw = acquire.into_raw().flat_map(typed(move |resource: A| {
            let (release, kept) = (Arc::clone(&release), resource.clone());
            ScopedEffect::<(), E, R>::add_finalizer_exit(move |exit| release(kept.clone(), exit))
                .raw
                .zip_right(succeed_once(resource))
        }));
        ScopedEffect::from_raw_unchecked(raw.uninterruptible())
    }

    /// Acquires a resource uninterruptibly, runs `use_resource` with it, and releases it however
    /// the use ends.
    #[must_use]
    pub fn acquire_use_release<B: Send + 'static, X>(
        acquire: Self,
        use_resource: impl Fn(A) -> Effect<B, E, R> + Send + Sync + 'static,
        release: impl Fn(A, &Exit<(), ()>) -> Effect<X, Infallible, R> + Send + Sync + 'static,
    ) -> Effect<B, E, R>
    where
        A: Clone + Sync,
    {
        let (use_resource, release) = (Arc::new(use_resource), Arc::new(release));
        Effect::uninterruptible_mask(move |restore| {
            let (use_resource, release) = (Arc::clone(&use_resource), Arc::clone(&release));
            let used = acquire.clone().into_raw().flat_map(typed(move |resource: A| {
                let (release, kept) = (Arc::clone(&release), resource.clone());
                restore
                    .apply(use_resource(resource))
                    .into_raw()
                    .on_exit(move |exit| release(kept.clone(), &erased_exit(exit)).into_raw())
            }));
            Effect::from_raw_unchecked(used)
        })
    }

    /// Starts `self` on a fiber tied to the current scope: closing the scope interrupts it.
    #[must_use]
    pub fn fork_scoped<E2: Send + Sync + 'static>(self) -> ScopedEffect<Fiber<A, E>, E2, R> {
        let raw = self.into_raw();
        ScopedEffect::from_raw_unchecked(current_scope(move |scope| {
            typed_fiber::<A, E>(raw.clone().fork_in(scope.as_raw().clone(), ForkOptions::new()))
        }))
    }

    /// Starts `self` on a fiber tied to `scope`: closing the scope interrupts it.
    #[must_use]
    pub fn fork_in<E2>(self, scope: &Scope) -> Effect<Fiber<A, E>, E2, R> {
        Effect::from_raw_unchecked(typed_fiber::<A, E>(
            self.into_raw().fork_in(scope.as_raw().clone(), ForkOptions::new()),
        ))
    }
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
