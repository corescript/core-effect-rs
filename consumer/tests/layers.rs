//! Layers, scopes, and managed runtimes from the packaged `effect_std`, as a downstream crate
//! wires an application.

use std::sync::{Arc, Mutex, PoisonError};

use effect_std::{Effect, Effectful, Has, Layer, ManagedRuntime, RunError, Service, Single};

#[derive(Clone)]
struct Store {
    name: &'static str,
}

impl Service for Store {
    const ID: &'static str = "consumer/Store";
}

fn store_name<R: Has<Store>>() -> Effect<&'static str, String, R> {
    Effect::service::<Store>().map(|store: Arc<Store>| store.name)
}

fn store_layer(released: &Arc<Mutex<bool>>) -> Layer<Single<Store>, String> {
    let released = Arc::clone(released);
    Layer::scoped(Effect::acquire_release(
        Effect::succeed(Store { name: "memory" }),
        move |_, _| {
            let released = Arc::clone(&released);
            Effect::sync(move || *released.lock().unwrap_or_else(PoisonError::into_inner) = true)
        },
    ))
}

#[tokio::test]
async fn a_layer_provides_and_releases_a_scoped_service() {
    let released = Arc::new(Mutex::new(false));
    let program = store_name().provide(store_layer(&released));

    assert_eq!(program.run().await.ok(), Some("memory"));
    assert!(*released.lock().unwrap_or_else(PoisonError::into_inner));
}

#[tokio::test]
async fn a_managed_runtime_runs_effects_until_disposed() {
    let released = Arc::new(Mutex::new(false));
    let runtime = ManagedRuntime::new(store_layer(&released));

    assert_eq!(runtime.run(store_name()).await.ok(), Some("memory"));
    assert!(!*released.lock().unwrap_or_else(PoisonError::into_inner));

    runtime.dispose().await;
    assert!(*released.lock().unwrap_or_else(PoisonError::into_inner));
    assert!(matches!(runtime.run(store_name()).await, Err(RunError::Layer(_))));
}
