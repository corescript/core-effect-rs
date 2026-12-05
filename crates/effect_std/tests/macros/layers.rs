use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

use effect_std::prelude::*;

use crate::support::{
    AppLayer, Bracketed, Labels, Log, Logger, Shouting, Store, describe, entries, labelled,
    resource,
};

#[layer]
struct NamedLayer {
    store: Store,
    logger: Logger,
}

#[layer]
struct LabelledLayer(Store, dyn Labels);

#[layer]
struct NamedLabelledLayer {
    labels: dyn Labels,
    store: Store,
}

/// A store layer whose acquisition and release `log` records.
pub(crate) fn store_layer(log: &Log) -> Layer<Single<Store>, String> {
    Store::layer_scoped(resource(log, "store").map(|name| Store { name }))
}

pub(crate) fn logger(log: &Log) -> Logger {
    Logger { log: Arc::clone(log) }
}

#[tokio::test]
async fn a_layer_struct_provides_every_service_it_lists() {
    let log = Log::default();
    let layer =
        AppLayer::layer(Store::layer(Store { name: "memory" }), Logger::layer(logger(&log)));

    assert_eq!(describe().provide(layer).run().await.ok().as_deref(), Some("store memory"));
    assert_eq!(entries(&log), ["described memory"]);
}

#[tokio::test]
async fn a_runtime_shares_a_named_layer_struct_until_disposed() {
    let log = Log::default();
    let runtime =
        ManagedRuntime::new(NamedLayer::layer(store_layer(&log), Logger::layer(logger(&log))));

    assert_eq!(runtime.run(describe()).await.ok().as_deref(), Some("store store"));
    assert_eq!(runtime.run(describe()).await.ok().as_deref(), Some("store store"));
    runtime.dispose().await;
    assert_eq!(
        entries(&log),
        ["acquire store", "described store", "described store", "release store"]
    );
}

#[tokio::test]
async fn a_layer_struct_lists_trait_services_as_trait_objects() {
    let tuple = LabelledLayer::layer(Store { name: "cart" }.into_layer(), Shouting.into_layer());
    let named =
        NamedLabelledLayer::layer(Bracketed.into_layer(), Store { name: "cart" }.into_layer());

    assert_eq!(labelled().provide(tuple).run().await.ok().as_deref(), Some("CART"));
    assert_eq!(labelled().provide(named).run().await.ok().as_deref(), Some("[cart]"));
}

fn value_semantics<L: Copy + Eq + Hash + Debug>() {}

#[test]
fn layer_structs_are_plain_values() {
    value_semantics::<AppLayer>();
    value_semantics::<NamedLayer>();
    value_semantics::<LabelledLayer>();
    value_semantics::<NamedLabelledLayer>();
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

#[tokio::test]
async fn merged_layers_name_trait_services_as_trait_objects() {
    let layer = merge_layers!(
        dyn Labels => Bracketed.into_layer(),
        Store { name: "merged" }.into_layer(),
    );

    assert_eq!(labelled().provide(layer).run().await.ok().as_deref(), Some("[merged]"));
}
