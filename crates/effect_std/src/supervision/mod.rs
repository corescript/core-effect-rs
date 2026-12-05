//! Fibers supervised until a scope closes: [`FiberSet`], [`FiberMap`], and [`FiberHandle`].

mod fiber_handle;
mod fiber_map;
mod fiber_set;

use std::convert::Infallible;
use std::sync::Arc;

pub use effect_rt::RunPolicy;
use effect_rt::{Failure as RawFailure, FailureCopier, FiberRegistry as RawFiberRegistry};

use crate::effect::Effect;

pub use fiber_handle::FiberHandle;
pub use fiber_map::FiberMap;
pub use fiber_set::FiberSet;

/// Copies failures of type `E` by cloning them, so `join` never shares them with the fiber.
fn copy_failures<E: Clone + Send + Sync + 'static>() -> FailureCopier {
    Arc::new(|failure: &RawFailure| {
        failure
            .downcast_ref::<E>()
            .map_or_else(|| failure.clone(), |error| RawFailure::new(error.clone()))
    })
}

/// An open registry whose `join` reports failures of type `E`.
fn registry<K, E>() -> RawFiberRegistry<K>
where
    K: Eq + std::hash::Hash + Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    RawFiberRegistry::new(copy_failures::<E>())
}

/// The finalizer that closes `registry` with its scope.
fn close<K, R>(registry: &RawFiberRegistry<K>) -> Effect<(), Infallible, R>
where
    K: Eq + std::hash::Hash + Clone + Send + Sync + 'static,
{
    Effect::from_raw_unchecked(registry.close())
}
