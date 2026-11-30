use std::sync::Arc;

use effect_std::prelude::*;

use crate::support::{AppEnv, Log, Logger, Store, describe, entries, resource};

#[environment]
struct NamedEnv {
    store: Store,
    logger: Logger,
}

/// A store layer whose acquisition and release `log` records.
pub(crate) fn store_layer(log: &Log) -> Layer<Single<Store>, String> {
    Store::layer_scoped(resource(log, "store").map(|name| Store { name }))
}

pub(crate) fn logger(log: &Log) -> Logger {
    Logger { log: Arc::clone(log) }
}

#[tokio::test]
async fn an_environment_layer_provides_every_service_it_lists() {
    let log = Log::default();
    let layer = AppEnv::layer(Store::layer(Store { name: "memory" }), Logger::layer(logger(&log)));

    assert_eq!(describe().provide(layer).run().await.ok().as_deref(), Some("store memory"));
    assert_eq!(entries(&log), ["described memory"]);
}

#[tokio::test]
async fn a_runtime_shares_a_named_environment_until_disposed() {
    let log = Log::default();
    let runtime =
        ManagedRuntime::make(NamedEnv::layer(store_layer(&log), Logger::layer(logger(&log))));

    assert_eq!(runtime.run(describe()).await.ok().as_deref(), Some("store store"));
    assert_eq!(runtime.run(describe()).await.ok().as_deref(), Some("store store"));
    runtime.dispose().await;
    assert_eq!(
        entries(&log),
        ["acquire store", "described store", "described store", "release store"]
    );
}

#[tokio::test]
async fn merged_layers_provide_every_service_they_merge() {
    let log = Log::default();
    let layer = merge_layers!(Store::layer(Store { name: "merged" }), Logger::layer(logger(&log)));

    assert_eq!(describe().provide(layer).run().await.ok().as_deref(), Some("store merged"));
    assert_eq!(entries(&log), ["described merged"]);
}

#[tokio::test]
async fn merged_services_can_be_named_or_read_from_layer_succeed() {
    let log = Log::default();
    let store = store_layer(&log);
    let layer = merge_layers!(Store => store, Layer::succeed(Logger { log: Arc::clone(&log) }),);

    assert_eq!(describe().provide(layer).run().await.ok().as_deref(), Some("store store"));
    assert_eq!(entries(&log), ["acquire store", "described store", "release store"]);
}
