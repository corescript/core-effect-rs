//! What the code `effect_macros` generates calls. Not public API: it changes without notice.

use std::sync::Arc;

pub use effect_macros::{
    __effect_body as effect_body, __merge_layers as merge_layers, __provide as provide,
    __provide_service as provide_service,
};

use crate::Effectful;
use crate::effect::Effect;
use crate::layer::Layer;
use crate::requirements::{Has, Service, Single};

/// Provides `service` to an effect whose environment `Env` the calling macro built from `S` and
/// `Rest`, leaving an effect that requires `Rest`.
///
/// Sound only when every service `Env` proves, other than `S`, is one `Rest` proves:
/// `provide_service!` guarantees that by construction.
pub fn provide_service_retyped<A, E, Env, Rest, S>(
    effect: Effect<A, E, Env>,
    service: S,
) -> Effect<A, E, Rest>
where
    Env: Has<S>,
    S: Service,
    A: Send + 'static,
    E: Send + Sync + 'static,
    Env: 'static,
    Rest: 'static,
{
    effect.retype::<A, E, Single<S>>().provide_service(service).retype()
}

/// Partial provision for trait-object services, with the environment proved by the macro.
pub fn provide_service_arc_retyped<A, E, Env, Rest, S>(
    effect: Effect<A, E, Env>,
    service: Arc<S>,
) -> Effect<A, E, Rest>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    Env: Has<S>,
    Rest: 'static,
    S: Service + ?Sized,
{
    effect.retype::<A, E, Single<S>>().provide_service_arc(service).retype()
}

/// Provides the services `layer` builds to an effect whose environment `Env` the calling macro
/// built from `Out`'s services and `Rest`, leaving an effect that requires `Rest`.
///
/// Sound only when every service `Env` proves is one `Out` or `Rest` proves: `provide!`
/// guarantees that by construction.
pub fn provide_layer_retyped<A, E, Env, Rest, Out>(
    effect: Effect<A, E, Env>,
    layer: Layer<Out, E>,
) -> Effect<A, E, Rest>
where
    A: Send + 'static,
    E: Clone + Send + Sync + 'static,
    Out: 'static,
    Env: 'static,
    Rest: 'static,
{
    effect.retype::<A, E, Out>().provide(layer).retype()
}
