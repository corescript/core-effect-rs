use std::sync::Arc;

use effect_std::prelude::*;

use crate::layers::{logger, store_layer};
use crate::support::{
    Analytics, AppLayer, Bracketed, Labels, Log, Logger, Shouting, Store, checkout, describe,
    entries, labelled,
};

fn analytics(events: &Log) -> Analytics {
    Analytics { events: Arc::clone(events) }
}

#[tokio::test]
async fn provide_service_leaves_the_remaining_requirements() {
    let (log, events) = (Log::default(), Log::default());
    let needs_rest = provide_service!(
        Store => Store { name: "partial" },
        in: checkout(),
        remaining: [Logger, Analytics]
    );
    let program = needs_rest
        .provide(merge_layers!(Logger::layer(logger(&log)), Analytics::layer(analytics(&events))));

    assert_eq!(program.run().await.ok().as_deref(), Some("store partial"));
    assert_eq!(entries(&log), ["described partial"]);
    assert_eq!(entries(&events), ["checkout"]);
}

#[tokio::test]
async fn provide_service_reads_the_service_from_a_struct_literal() {
    let log = Log::default();
    let needs_logger =
        provide_service!(Store { name: "inferred" }, in: describe(), remaining: [Logger]);

    let program = needs_logger.provide_service(logger(&log));
    assert_eq!(program.run().await.ok().as_deref(), Some("store inferred"));
}

#[tokio::test]
async fn partial_provisions_chain() {
    let (log, events) = (Log::default(), Log::default());
    let needs_logger = provide_service!(
        Store { name: "chained" },
        in: checkout(),
        remaining: [Logger, Analytics],
    );
    let needs_analytics =
        provide_service!(Logger => logger(&log), in: needs_logger, remaining: [Analytics]);

    let program = needs_analytics.provide_service(analytics(&events));
    assert_eq!(program.run().await.ok().as_deref(), Some("store chained"));
    assert_eq!(entries(&events), ["checkout"]);
}

#[tokio::test]
async fn provide_builds_a_layer_struct_and_leaves_the_rest() {
    let (log, events) = (Log::default(), Log::default());
    let layer = AppLayer::layer(store_layer(&log), Logger::layer(logger(&log)));
    let needs_analytics =
        provide!([Store, Logger] => layer, in: checkout(), remaining: [Analytics]);

    let program = needs_analytics.provide_service(analytics(&events));
    assert_eq!(program.run().await.ok().as_deref(), Some("store store"));
    assert_eq!(entries(&log), ["acquire store", "described store", "release store"]);
}

#[tokio::test]
async fn provide_reads_the_service_of_a_single_service_layer() {
    let log = Log::default();
    let needs_logger =
        provide!(Store::layer(Store { name: "single" }), in: describe(), remaining: [Logger]);
    let named = provide!(
        Store => Store::layer(Store { name: "named" }),
        in: describe(),
        remaining: [Logger]
    );

    let program = needs_logger.zip(named).provide_service(logger(&log));
    assert_eq!(
        program.run().await.ok(),
        Some((String::from("store single"), String::from("store named")))
    );
}

#[tokio::test]
async fn provide_with_nothing_remaining_runs_anywhere() {
    let log = Log::default();
    let layer =
        AppLayer::layer(Store::layer(Store { name: "complete" }), Logger::layer(logger(&log)));
    let program = provide!([Store, Logger] => layer, in: describe());

    assert_eq!(program.run().await.ok().as_deref(), Some("store complete"));
}

#[tokio::test]
async fn provide_service_shares_an_implementation_of_a_trait_service() {
    let needs_store =
        provide_service!(dyn Labels => Arc::new(Shouting), in: labelled(), remaining: [Store]);
    let shared: Arc<dyn Labels> = Arc::new(Bracketed);
    let needs_labels = provide_service!(
        Store { name: "kept" },
        in: labelled(),
        remaining: [dyn Labels],
    );

    let shouted = needs_store.provide_service(Store { name: "cart" });
    let bracketed = needs_labels.provide_service_arc(shared);
    assert_eq!(shouted.run().await.ok().as_deref(), Some("CART"));
    assert_eq!(bracketed.run().await.ok().as_deref(), Some("[kept]"));
}

#[tokio::test]
async fn provide_lists_trait_services_as_trait_objects() {
    let needs_store =
        provide!(dyn Labels => Shouting.into_layer(), in: labelled(), remaining: [Store]);
    let both =
        merge_layers!(dyn Labels => Bracketed.into_layer(), Store { name: "both" }.into_layer());
    let complete = provide!([dyn Labels, Store] => both, in: labelled());

    let shouted = needs_store.provide_service(Store { name: "cart" });
    assert_eq!(shouted.run().await.ok().as_deref(), Some("CART"));
    assert_eq!(complete.run().await.ok().as_deref(), Some("[both]"));
}

#[service]
trait Suffix: Send + Sync {
    fn suffix(&self) -> &'static str;
}

struct Exclaim;

impl Suffix for Exclaim {
    fn suffix(&self) -> &'static str {
        "!"
    }
}

fn announce<R: Has<Store> + Has<dyn Labels> + Has<dyn Suffix>>() -> Effect<String, String, R> {
    effect! {
        let label = yield_!(labelled());
        let suffix = yield_!(dyn Suffix);
        Ok(format!("{label}{}", suffix.suffix()))
    }
}

#[tokio::test]
async fn remaining_trait_services_are_provided_by_merged_layers() {
    let partial = provide_service!(
        Store { name: "cart" },
        in: announce(),
        remaining: [dyn Labels, dyn Suffix],
    );
    let rest =
        merge_layers!(dyn Labels => Shouting.into_layer(), dyn Suffix => Exclaim.into_layer());

    assert_eq!(partial.provide(rest).run().await.ok().as_deref(), Some("CART!"));
}
