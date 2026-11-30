use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::{
    ExecutionStrategy, MemoMap, RawCause, RawContext, RawEffect, RawExit, RawLayer, RawScope,
    RawValue,
};

use crate::cause::Cause;
use crate::context::Context;
use crate::convert::{cause_from_shared_raw, fail_once, succeed_once, typed};
use crate::effect::{Effect, Variance};
use crate::references::CURRENT_MEMO_MAP;
use crate::requirements::{NoRequirements, Service, ServiceWitness, Single};
use crate::scope::Scope;
use crate::scoped::ScopedEffect;

/// A recipe for the services of the environment `Out`, built by an effect that may fail with `E`
/// and requires `In`.
///
/// Building is memoized: within one [`MemoMap`] — shared by nested [`Effect::provide`] calls and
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

impl<Out, E, In> Layer<Out, E, In>
where
    Out: 'static,
    E: Clone + Send + Sync + 'static,
    In: 'static,
{
    fn recover<E2>(
        self,
        handler: impl Fn(Cause<E>) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        let (inner, handler) = (self.raw, Arc::new(handler));
        Layer::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let (handler, memo, scope) = (Arc::clone(&handler), memo.clone(), scope.clone());
            inner.build(&memo, &scope).catch_cause(move |cause| {
                handler(cause_from_shared_raw(cause)).raw.build(&memo, &scope)
            })
        }))
    }

    /// Transforms the layer's typed failures with `f`.
    #[must_use]
    pub fn map_error<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> E2 + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        let f = Arc::new(f);
        self.recover(move |cause| {
            let f = Arc::clone(&f);
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(cause.clone().map_error(|error| f(error)))
            }))
        })
    }

    /// Recovers from any failure with the layer `f` builds from the cause.
    #[must_use]
    pub fn catch_cause<E2>(
        self,
        f: impl Fn(Cause<E>) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        self.recover(f)
    }

    /// Recovers from a typed failure with the layer `f` builds from the first error; causes
    /// with a defect are not recovered.
    #[must_use]
    pub fn catch<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        self.recover(move |cause| {
            if cause.has_fails()
                && !cause.has_dies()
                && let Ok(error) = cause.clone().into_error()
            {
                return f(error);
            }
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(crate::effect::reject_failures::<E, E2>(cause.clone()))
            }))
        })
    }

    /// Builds `that` instead after a typed failure.
    #[must_use]
    pub fn or_else<E2: Send + Sync + 'static>(
        self,
        that: Layer<Out, E2, In>,
    ) -> Layer<Out, E2, In> {
        let that = that.raw;
        self.catch(move |_| Layer::from_raw_unchecked(that.clone()))
    }

    /// Turns typed failures into defects, so the layer cannot fail.
    #[must_use]
    pub fn or_die<E2: Send + Sync + 'static>(self) -> Layer<Out, E2, In> {
        self.recover(|cause| {
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(crate::effect::reject_failures::<E, E2>(cause.clone()))
            }))
        })
    }

    /// Runs the effect `f` builds from the built services, then provides them.
    #[must_use]
    pub fn tap<X>(
        self,
        f: impl Fn(&Context<Out>) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let (inner, f) = (self.raw, Arc::new(f));
        Self::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let f = Arc::clone(&f);
            inner.build(memo, scope).flat_map(typed(move |context: RawContext| {
                f(&Context::from_raw_unchecked(context.clone()))
                    .into_raw()
                    .zip_right(succeed_once(context))
            }))
        }))
    }

    /// Runs the effect `f` builds from the cause when the layer fails, then fails as before.
    #[must_use]
    pub fn tap_cause<X>(
        self,
        f: impl Fn(&Cause<E>) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let (inner, f) = (self.raw, Arc::new(f));
        Self::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let f = Arc::clone(&f);
            inner.build(memo, scope).catch_cause(move |raw: RawCause| {
                let cause = cause_from_shared_raw::<E>(raw);
                f(&cause).into_raw().zip_right(fail_once(cause))
            })
        }))
    }

    /// Runs the effect `f` builds from the first typed error when the layer fails, then fails as
    /// before.
    #[must_use]
    pub fn tap_error<X: Send + 'static>(
        self,
        f: impl Fn(&E) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        self.tap_cause(move |cause| match cause.find_error_option() {
            Some(error) => f(error).as_void(),
            None => Effect::unit(),
        })
    }

    /// Builds the layer in the current scope, succeeding with its services.
    #[must_use]
    pub fn build(self) -> ScopedEffect<Context<Out>, E, In> {
        let raw = self.raw;
        ScopedEffect::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            let (raw, memo) = (raw.clone(), ambient_memo(&fiber.context()));
            match fiber.context().get_as::<Scope>(Scope::ID) {
                Some(scope) => typed_context::<Out>(raw.build(&memo, scope.as_raw())),
                None => {
                    RawEffect::die(effect_rt::Defect::new("a scoped effect ran without a scope"))
                }
            }
        }))
    }

    /// Builds the layer with its resources in `scope`, succeeding with its services.
    #[must_use]
    pub fn build_with_scope(self, scope: &Scope) -> Effect<Context<Out>, E, In> {
        let (raw, scope) = (self.raw, scope.as_raw().clone());
        Effect::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            typed_context::<Out>(raw.build(&ambient_memo(&fiber.context()), &scope))
        }))
    }
}

fn typed_context<Out: 'static>(built: RawEffect) -> RawEffect {
    built.flat_map(typed(|context: RawContext| {
        succeed_once(Context::<Out>::from_raw_unchecked(context))
    }))
}

pub(crate) fn ambient_memo(context: &RawContext) -> MemoMap {
    context
        .get_as::<MemoMap>(CURRENT_MEMO_MAP)
        .map_or_else(MemoMap::new, |memo| MemoMap::clone(&memo))
}

/// Builds `layer` in a new scope with `memo`, runs `body` with its services and the memo map,
/// and closes the scope with the body's exit. `on_layer_failure` types a failed build.
pub(crate) fn provide_layer(
    body: RawEffect,
    layer: RawLayer,
    memo: impl Fn(&RawContext) -> MemoMap + Send + Sync + 'static,
    on_layer_failure: impl Fn(RawCause) -> RawEffect + Send + Sync + 'static,
) -> RawEffect {
    let on_layer_failure = Arc::new(on_layer_failure);
    RawEffect::with_fiber(move |fiber| {
        let memo = memo(&fiber.context());
        let scope = RawScope::new(ExecutionStrategy::Sequential);
        let (body, on_layer_failure, provided_memo) =
            (body.clone(), Arc::clone(&on_layer_failure), memo.clone());
        let built = layer.build(&memo, &scope).catch_cause(move |cause| on_layer_failure(cause));
        built
            .flat_map(typed(move |provided: RawContext| {
                body.clone().provide_context(
                    provided.insert(CURRENT_MEMO_MAP, Arc::new(provided_memo.clone())),
                )
            }))
            .on_exit(move |exit| scope.close(exit.erased()))
    })
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
    R: 'static,
{
    /// Provides the services `layer` builds, sharing already-built layers through the ambient
    /// memo map, and releases them when `self` finishes.
    #[must_use]
    pub fn provide<In>(self, layer: Layer<R, E, In>) -> Effect<A, E, In> {
        Effect::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.raw,
            ambient_memo,
            |cause| fail_once(cause_from_shared_raw::<E>(cause)),
        ))
    }

    /// Like [`Effect::provide`], with a new memo map, so no layer built outside is reused.
    #[must_use]
    pub fn provide_local<In>(self, layer: Layer<R, E, In>) -> Effect<A, E, In> {
        Effect::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.raw,
            |_| MemoMap::new(),
            |cause| fail_once(cause_from_shared_raw::<E>(cause)),
        ))
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Like [`Effect::provide`] for a layer with another failure type, converted with `From`.
    #[must_use]
    pub fn provide_with_error<LayerE, In>(self, layer: Layer<R, LayerE, In>) -> Effect<A, E, In>
    where
        E: From<LayerE>,
        LayerE: Clone + Send + Sync + 'static,
    {
        Effect::from_raw_unchecked(provide_layer(
            self.into_raw(),
            layer.raw,
            ambient_memo,
            |cause| fail_once(cause_from_shared_raw::<LayerE>(cause).map_error(E::from)),
        ))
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
