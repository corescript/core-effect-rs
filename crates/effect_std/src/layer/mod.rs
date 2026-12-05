use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{
    Context as RawContext, Effect as RawEffect, Exit as RawExit, Layer as RawLayer,
    Scope as RawScope, Value as RawValue,
};

use crate::context::{Context, service_entry};
use crate::convert::typed;
use crate::effect::{Effect, Variance};
use crate::requirements::{NoRequirements, Service, ServiceWitness, Single};
use crate::scope::Scope;
use crate::scoped::ScopedEffect;

mod provide;
mod recovery;

pub(crate) use provide::{ambient_memo, provide_layer};

/// A recipe for the services of the environment `Out`, built by an effect that may fail with `E`
/// and requires `In`.
///
/// Building is memoized: within one [`MemoMap`](crate::MemoMap) — shared by nested
/// [`Effectful::provide`](crate::Effectful::provide) calls and by a
/// [`ManagedRuntime`](crate::ManagedRuntime) — each layer builds once however many dependents
/// share it, and its resources are released when the last of them finishes. [`Layer::fresh`]
/// and [`Effectful::provide_local`](crate::Effectful::provide_local) opt out.
///
/// Failures of a layer may be observed by several dependents, so layer failure types are `Clone`.
#[must_use = "a layer does nothing until an effect or runtime builds it"]
pub struct Layer<Out, E = Infallible, In = NoRequirements> {
    raw: RawLayer,
    _marker: Variance<Out, E, In>,
}

impl<Out, E, In> Layer<Out, E, In> {
    pub(crate) fn from_raw_unchecked(raw: RawLayer) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The erased layer, for interop with `effect_rt`.
    pub fn into_raw(self) -> RawLayer {
        self.raw
    }

    /// A layer providing the services and references `context` holds.
    pub fn succeed_context(context: Context<Out>) -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(context.into_raw()))
    }

    /// The same layer, built anew wherever it is used instead of shared.
    pub fn fresh(self) -> Self {
        Self::from_raw_unchecked(self.raw.fresh())
    }

    /// Feeds the services `dependency` builds into this layer's requirements.
    pub fn provide<DepIn>(self, dependency: Layer<In, E, DepIn>) -> Layer<Out, E, DepIn> {
        Layer::from_raw_unchecked(self.raw.provide(dependency.raw))
    }

    /// Merges single-service layers into the environment `environment` proves they provide.
    ///
    /// The layer macros call this with a value built from each part's [`Layer::witness`];
    /// application code uses those macros instead.
    #[doc(hidden)]
    pub fn from_parts(_environment: Out, parts: Vec<RawLayer>) -> Self {
        Self::from_raw_unchecked(RawLayer::merge_all(parts))
    }
}

/// The context a single-service layer builds: `service` under `S`'s identifier.
fn service_context<S: Service + ?Sized>(service: Arc<S>) -> RawValue {
    RawValue::owned(RawContext::empty().insert(S::ID, service_entry(service)))
}

/// The raw build of a single-service layer from `built`, an effect producing a `T` that
/// `share` turns into the service.
fn service_build<S: Service + ?Sized, T: 'static>(
    built: RawEffect,
    share: fn(T) -> Arc<S>,
) -> RawEffect {
    built.flat_map(typed(move |service: T| {
        RawEffect::once(RawExit::Success(service_context(share(service))))
    }))
}

fn with_scope(effect: RawEffect, scope: &RawScope) -> RawEffect {
    effect.provide_context(
        RawContext::empty().insert(Scope::ID, Scope::from_raw(scope.clone()).into_context_entry()),
    )
}

impl<S: Service, E, In> Layer<Single<S>, E, In>
where
    E: Send + Sync + 'static,
    In: 'static,
{
    /// A layer providing `service`, shared by every use.
    pub fn succeed(service: S) -> Self {
        Self::succeed_arc(Arc::new(service))
    }

    /// A layer providing the service `f` computes when the layer builds.
    pub fn sync(f: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::effect(Effect::sync(f))
    }

    /// A layer providing the service `effect` produces.
    pub fn effect(effect: Effect<S, E, In>) -> Self {
        let raw = effect.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, _| {
            service_build::<S, S>(raw.clone(), Arc::new)
        }))
    }

    /// A layer providing the service `scoped` produces; what it acquires is released when the
    /// layer's last dependent finishes.
    pub fn scoped(scoped: ScopedEffect<S, E, In>) -> Self {
        let raw = scoped.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, scope| {
            service_build::<S, S>(with_scope(raw.clone(), scope), Arc::new)
        }))
    }
}

impl<S: Service + ?Sized, E, In> Layer<Single<S>, E, In>
where
    E: Send + Sync + 'static,
    In: 'static,
{
    /// A layer providing the shared `service`, which may be unsized, such as an
    /// `Arc<dyn CartStore>`.
    pub fn succeed_arc(service: Arc<S>) -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(
            RawContext::empty().insert(S::ID, service_entry(service)),
        ))
    }

    /// A layer providing the shared service `effect` produces.
    pub fn effect_arc(effect: Effect<Arc<S>, E, In>) -> Self {
        let raw = effect.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, _| {
            service_build::<S, Arc<S>>(raw.clone(), std::convert::identity)
        }))
    }

    /// A layer providing the shared service `scoped` produces; what it acquires is released
    /// when the layer's last dependent finishes.
    pub fn scoped_arc(scoped: ScopedEffect<Arc<S>, E, In>) -> Self {
        let raw = scoped.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, scope| {
            service_build::<S, Arc<S>>(with_scope(raw.clone(), scope), std::convert::identity)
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
    pub fn empty() -> Self {
        Self::from_raw_unchecked(RawLayer::succeed(RawContext::empty()))
    }

    /// A layer that runs `effect` for its effects when it builds and provides nothing.
    pub fn effect_discard<X>(effect: Effect<X, E, In>) -> Self {
        let raw = effect.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, _| {
            raw.clone().map(|_| RawValue::owned(RawContext::empty()))
        }))
    }

    /// A layer that runs `scoped` when it builds, keeping what it acquires until the layer's last
    /// dependent finishes, and provides nothing.
    pub fn scoped_discard<X>(scoped: ScopedEffect<X, E, In>) -> Self {
        let raw = scoped.into_raw();
        Self::from_raw_unchecked(RawLayer::new(move |_, scope| {
            with_scope(raw.clone(), scope).map(|_| RawValue::owned(RawContext::empty()))
        }))
    }
}

impl<E, In> Default for Layer<NoRequirements, E, In>
where
    E: Send + Sync + 'static,
    In: 'static,
{
    /// A layer providing nothing, like [`Layer::empty`].
    fn default() -> Self {
        Self::empty()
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
