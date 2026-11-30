use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{RawContext, RawEffect, RawExit, RawLayer, RawScope, RawValue};

use crate::context::Context;
use crate::convert::typed;
use crate::effect::{Effect, Variance};
use crate::requirements::{NoRequirements, Service, ServiceWitness, Single};
use crate::scope::Scope;
use crate::scoped::ScopedEffect;

mod provide;
mod recovery;

/// A recipe for the services of the environment `Out`, built by an effect that may fail with `E`
/// and requires `In`.
///
/// Building is memoized: within one [`MemoMap`](crate::MemoMap) — shared by nested [`Effect::provide`] calls and
/// by a [`ManagedRuntime`](crate::ManagedRuntime) — each layer builds once however many
/// dependents share it, and its resources are released when the last of them finishes.
/// [`Layer::fresh`] and [`Effect::provide_local`] opt out.
///
/// Failures of a layer may be observed by several dependents, so layer failure types are `Clone`.
pub struct Layer<Out, E = Infallible, In = NoRequirements> {
    raw: RawLayer,
    _marker: Variance<Out, E, In>,
}

impl<Out, E, In> Layer<Out, E, In> {
    pub(crate) fn from_raw_unchecked(raw: RawLayer) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The erased layer, for interop with `effect_rt`.
    #[must_use]
    pub fn into_raw(self) -> RawLayer {
        self.raw
    }

    /// A layer providing the services and references `context` holds.
    #[must_use]
    pub fn succeed_context(context: Context<Out>) -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(context.into_raw()))
    }

    /// The same layer, built anew wherever it is used instead of shared.
    #[must_use]
    pub fn fresh(self) -> Self {
        Self::from_raw_unchecked(self.raw.fresh())
    }

    /// Feeds the services `dependency` builds into this layer's requirements.
    #[must_use]
    pub fn provide<DepIn>(self, dependency: Layer<In, E, DepIn>) -> Layer<Out, E, DepIn> {
        Layer::from_raw_unchecked(self.raw.provide(dependency.raw))
    }

    /// Merges single-service layers into the environment `environment` proves they provide.
    ///
    /// The environment macros call this with a value built from each part's
    /// [`Layer::witness`]; application code uses those macros instead.
    #[doc(hidden)]
    #[must_use]
    pub fn from_parts(_environment: Out, parts: Vec<RawLayer>) -> Self {
        Self::from_raw_unchecked(RawLayer::merge_all(parts))
    }
}

fn service_context<S: Service>(service: S) -> RawValue {
    RawValue::owned(RawContext::empty().insert(S::ID, Arc::new(service)))
}

fn with_scope(effect: RawEffect, scope: &RawScope) -> RawEffect {
    effect.provide_context(
        RawContext::empty().insert(Scope::ID, Arc::new(Scope::from_raw(scope.clone()))),
    )
}

impl<S: Service, E, In> Layer<Single<S>, E, In>
where
    E: Send + Sync + 'static,
    In: 'static,
{
    /// A layer providing `service`, shared by every use.
    #[must_use]
    pub fn succeed(service: S) -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(
            RawContext::empty().insert(S::ID, Arc::new(service)),
        ))
    }

    /// A layer providing the service `f` computes when the layer builds.
    #[must_use]
    pub fn sync(f: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::effect(Effect::sync(f))
    }

    /// A layer providing the service `effect` produces.
    #[must_use]
    pub fn effect(effect: Effect<S, E, In>) -> Self {
        let raw = effect.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, _| {
            raw.clone().flat_map(typed(|service: S| {
                RawEffect::once(RawExit::Success(service_context(service)))
            }))
        }))
    }

    /// A layer providing the service `scoped` produces; what it acquires is released when the
    /// layer's last dependent finishes.
    #[must_use]
    pub fn scoped(scoped: ScopedEffect<S, E, In>) -> Self {
        let raw = scoped.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, scope| {
            with_scope(raw.clone(), scope).flat_map(typed(|service: S| {
                RawEffect::once(RawExit::Success(service_context(service)))
            }))
        }))
    }

    /// The proof that this layer provides `S`, for building environments from layers.
    #[must_use]
    pub fn witness(&self) -> ServiceWitness<S> {
        ServiceWitness::new()
    }
}

impl<E, In> Layer<NoRequirements, E, In>
where
    E: Send + Sync + 'static,
    In: 'static,
{
    /// A layer providing nothing.
    #[must_use]
    pub fn empty() -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(RawContext::empty()))
    }

    /// A layer that runs `effect` for its effects when it builds and provides nothing.
    #[must_use]
    pub fn effect_discard<X>(effect: Effect<X, E, In>) -> Self {
        let raw = effect.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, _| {
            raw.clone().map(|_| RawValue::owned(RawContext::empty()))
        }))
    }

    /// A layer that runs `scoped` when it builds, keeping what it acquires until the layer's last
    /// dependent finishes, and provides nothing.
    #[must_use]
    pub fn scoped_discard<X>(scoped: ScopedEffect<X, E, In>) -> Self {
        let raw = scoped.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, scope| {
            with_scope(raw.clone(), scope).map(|_| RawValue::owned(RawContext::empty()))
        }))
    }
}

impl<Out, E, In> Clone for Layer<Out, E, In> {
    fn clone(&self) -> Self {
        Self::from_raw_unchecked(self.raw.clone())
    }
}

impl<Out, E, In> fmt::Debug for Layer<Out, E, In> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Layer").field(&self.raw).finish()
    }
}
