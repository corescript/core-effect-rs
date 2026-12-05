use std::convert::Infallible;
use std::sync::Arc;

use effect_rt::{Effect as RawEffect, ExecutionStrategy};

use super::ScopedEffect;
use crate::convert::{succeed_once, typed};
use crate::effect::Effect;
use crate::exit::Exit;
use crate::scope::{CloseableScope, Scope, erased_exit};

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Opens a scope, runs `scoped` in it, and closes the scope with its exit, releasing what it
    /// acquired; the result keeps every requirement of `R`.
    pub fn scoped<
        Eff: crate::Effectful<Success = A, Failure = E, Requirements = R, Scope = crate::Scoped>,
    >(
        scoped: Eff,
    ) -> Self {
        let raw = scoped.into_raw();
        Self::scoped_with(move |scope| {
            ScopedEffect::<A, E, R>::from_raw_unchecked(raw.clone()).provide_scope(scope)
        })
    }

    /// Opens a scope, runs the effect `f` builds from it, and closes the scope with its exit.
    pub fn scoped_with(f: impl Fn(&Scope) -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::suspend(move || {
            let closeable = CloseableScope::new(ExecutionStrategy::Sequential);
            let body = f(closeable.scope()).into_raw();
            body.on_exit(move |exit| closeable.close_raw(exit))
        }))
    }

    /// Acquires a resource uninterruptibly and registers `release` on the current scope; release
    /// receives a clone of the resource and how the scope closed. Resources that are not `Clone`
    /// can be acquired as an `Arc`.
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
}
