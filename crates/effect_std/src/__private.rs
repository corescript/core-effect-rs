//! What the code `effect_macros` generates calls. Not public API: it changes without notice.

use std::sync::Arc;

pub use effect_macros::{
    __effect_body as effect_body, __merge_layers as merge_layers, __provide as provide,
    __provide_service as provide_service,
};

use crate::effect::Effect;
use crate::generator::YieldEffect;
use crate::layer::Layer;
use crate::requirements::{Has, Service, Single};
use crate::scoped::{ScopedEffect, ScopedYielder};

/// What `yield_!` accepts in a scoped body: an [`Effect`], or a [`ScopedEffect`] that acquires
/// into the body's scope.
#[diagnostic::on_unimplemented(
    message = "`yield_!` in a scoped body takes an `Effect` or a `ScopedEffect`, not `{Self}`",
    label = "not an effect this body can yield"
)]
pub trait ScopedYieldable<E, R> {
    /// The value the yield resumes with.
    type Value;

    /// Yields `self` from the body `yielder` drives.
    fn yield_in(self, yielder: &ScopedYielder<E, R>) -> YieldEffect<Self::Value>;
}

impl<A, E, R> ScopedYieldable<E, R> for Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    type Value = A;

    fn yield_in(self, yielder: &ScopedYielder<E, R>) -> YieldEffect<A> {
        yielder.run(self)
    }
}

impl<A, E, R> ScopedYieldable<E, R> for ScopedEffect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    type Value = A;

    fn yield_in(self, yielder: &ScopedYielder<E, R>) -> YieldEffect<A> {
        yielder.scoped(self)
    }
}

/// Runs `scoped` inside the span `name`, as [`Effect::with_span`] does for effects.
#[must_use]
pub fn scoped_with_span<A, E, R>(
    scoped: ScopedEffect<A, E, R>,
    name: impl Into<Arc<str>>,
) -> ScopedEffect<A, E, R> {
    ScopedEffect::from_raw_unchecked(scoped.into_raw().with_span(name))
}

/// Provides `service` to an effect whose environment `Env` the calling macro built from `S` and
/// `Rest`, leaving an effect that requires `Rest`.
///
/// Sound only when every service `Env` proves, other than `S`, is one `Rest` proves:
/// `provide_service!` guarantees that by construction.
#[must_use]
pub fn provide_service_retyped<A, E, Env, Rest, S>(
    effect: Effect<A, E, Env>,
    service: S,
) -> Effect<A, E, Rest>
where
    Env: Has<S>,
    S: Service,
{
    effect.retype::<A, E, Single<S>>().provide_service(service).retype()
}

/// Provides the services `layer` builds to an effect whose environment `Env` the calling macro
/// built from `Out`'s services and `Rest`, leaving an effect that requires `Rest`.
///
/// Sound only when every service `Env` proves is one `Out` or `Rest` proves: `provide!`
/// guarantees that by construction.
#[must_use]
pub fn provide_layer_retyped<A, E, Env, Rest, Out>(
    effect: Effect<A, E, Env>,
    layer: Layer<Out, E>,
) -> Effect<A, E, Rest>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
    Out: 'static,
{
    effect.retype::<A, E, Out>().provide(layer).retype()
}
