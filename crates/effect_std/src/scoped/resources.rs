use std::convert::Infallible;
use std::sync::Arc;

use effect_rt::{ExecutionStrategy, ForkOptions, RawEffect};

use super::{ScopedEffect, current_scope, typed_fiber};
use crate::convert::{succeed_once, typed};
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::requirements::Service;
use crate::scope::{CloseableScope, Scope, erased_exit};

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
        self.fork_scoped_with(ForkOptions::new())
    }

    /// Like [`Effect::fork_scoped`], with `options` for how the fiber starts.
    #[must_use]
    pub fn fork_scoped_with<E2: Send + Sync + 'static>(
        self,
        options: ForkOptions,
    ) -> ScopedEffect<Fiber<A, E>, E2, R> {
        let raw = self.into_raw();
        ScopedEffect::from_raw_unchecked(current_scope(move |scope| {
            typed_fiber::<A, E>(raw.clone().fork_in(scope.as_raw().clone(), options))
        }))
    }

    /// Starts `self` on a fiber tied to `scope`: closing the scope interrupts it.
    #[must_use]
    pub fn fork_in<E2>(self, scope: &Scope) -> Effect<Fiber<A, E>, E2, R> {
        self.fork_in_with(scope, ForkOptions::new())
    }

    /// Like [`Effect::fork_in`], with `options` for how the fiber starts.
    #[must_use]
    pub fn fork_in_with<E2>(
        self,
        scope: &Scope,
        options: ForkOptions,
    ) -> Effect<Fiber<A, E>, E2, R> {
        Effect::from_raw_unchecked(typed_fiber::<A, E>(
            self.into_raw().fork_in(scope.as_raw().clone(), options),
        ))
    }
}
