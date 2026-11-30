use std::sync::Arc;

use effect_std::prelude::*;

use crate::environments::{logger, store_layer};
use crate::support::{Analytics, AppEnv, Log, Logger, Store, checkout, describe, entries};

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
async fn provide_builds_an_environment_layer_and_leaves_the_rest() {
    let (log, events) = (Log::default(), Log::default());
    let layer = AppEnv::layer(store_layer(&log), Logger::layer(logger(&log)));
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
        AppEnv::layer(Store::layer(Store { name: "complete" }), Logger::layer(logger(&log)));
    let program = provide!([Store, Logger] => layer, in: describe());

    assert_eq!(program.run().await.ok().as_deref(), Some("store complete"));
}
