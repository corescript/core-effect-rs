use std::sync::Arc;

use effect_rt::{
    Cause as RawCause, Context as RawContext, Effect as RawEffect, ExecutionStrategy,
    Layer as RawLayer, MemoMap, Scope as RawScope,
};

use super::Layer;
use crate::context::Context;
use crate::convert::{succeed_once, typed};
use crate::effect::Effect;
use crate::references::CURRENT_MEMO_MAP;
use crate::scope::Scope;
use crate::scoped::ScopedEffect;

impl<Out, E, In> Layer<Out, E, In>
where
    Out: 'static,
    E: Clone + Send + Sync + 'static,
    In: 'static,
{
    /// Builds the layer in the current scope, succeeding with its services.
    pub fn build(self) -> ScopedEffect<Context<Out>, E, In> {
        let raw = self.raw;
        ScopedEffect::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            let (raw, memo) = (raw.clone(), ambient_memo(&fiber.context()));
            match Scope::from_context(&fiber.context()) {
                Some(scope) => typed_context::<Out>(raw.build(&memo, scope.as_raw())),
                None => {
                    RawEffect::die(effect_rt::Defect::new("a scoped effect ran without a scope"))
                }
            }
        }))
    }

    /// Builds the layer with its resources in `scope`, succeeding with its services.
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

/// The memo map of the running fiber's context, or a new one when it has none.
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
