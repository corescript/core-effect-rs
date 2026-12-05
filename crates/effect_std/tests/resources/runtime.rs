use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{
    Concurrency, Effect, Effectful, Layer, ManagedRuntime, RunError, Service, Single,
};

use crate::support::{Gate, Log, entries, record};

#[derive(Clone)]
struct Counter {
    id: usize,
}

impl Service for Counter {
    const ID: &'static str = "test/Counter";
}

fn counter_layer(builds: &Arc<AtomicUsize>, log: &Log) -> Layer<Single<Counter>> {
    let (builds, log) = (Arc::clone(builds), log.clone());
    Layer::scoped(Effect::acquire_release(
        Effect::sync(move || Counter { id: builds.fetch_add(1, Ordering::SeqCst) + 1 }),
        move |_, _| record(&log, "counter released"),
    ))
}

fn counter_id() -> Effect<usize, String, Single<Counter>> {
    Effect::service::<Counter>().map(|counter: Arc<Counter>| counter.id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_runtime_builds_its_layer_once_across_concurrent_runs() {
    let (builds, log) = (Arc::new(AtomicUsize::new(0)), Log::default());
    let runtime = ManagedRuntime::new(counter_layer(&builds, &log));

    let runs: Vec<_> = (0..8)
        .map(|_| {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.run(counter_id()).await.ok() })
        })
        .collect();
    let mut ids = Vec::new();
    for run in runs {
        ids.push(run.await.ok().flatten());
    }
    assert_eq!(ids, vec![Some(1); 8]);
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    assert!(entries(&log).is_empty());

    runtime.dispose().await;
    assert_eq!(entries(&log), vec!["counter released"]);
}

#[tokio::test]
async fn effects_run_by_a_runtime_can_use_concurrency_and_generic_requirements() {
    let (builds, log) = (Arc::new(AtomicUsize::new(0)), Log::default());
    let runtime = ManagedRuntime::new(counter_layer(&builds, &log));
    let both = Effect::all([counter_id(), counter_id()], Concurrency::Unbounded);

    assert_eq!(runtime.run(both).await.ok(), Some(vec![1, 1]));
    runtime.dispose().await;
}

#[tokio::test]
async fn a_layer_that_fails_to_build_fails_every_run_with_its_cause() {
    let failing: Layer<Single<Counter>, &'static str> = Layer::effect(Effect::fail("no counter"));
    let runtime = ManagedRuntime::new(failing);

    for _ in 0..2 {
        let result = runtime.run(counter_id()).await;
        assert!(
            matches!(result, Err(RunError::Layer(cause)) if cause.first_error() == Some(&"no counter"))
        );
    }
}

#[tokio::test]
async fn disposing_during_the_first_build_waits_for_it_and_releases_what_it_built() {
    let (log, gate) = (Log::default(), Gate::new());
    let (acquire_log, release_log) = (log.clone(), log.clone());
    let layer: Layer<Single<Counter>> = Layer::scoped(Effect::acquire_release(
        gate.wait().zip_right(record(&acquire_log, "acquired")).as_value(Counter { id: 1 }),
        move |_, _| record(&release_log, "released"),
    ));
    let runtime = ManagedRuntime::new(layer);
    let running = tokio::spawn({
        let runtime = runtime.clone();
        async move { drop(runtime.run(counter_id()).await) }
    });
    settle().await;
    let disposing = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.dispose().await }
    });
    settle().await;
    assert!(!disposing.is_finished(), "dispose waits for the build in flight");

    gate.open();
    assert!(disposing.await.is_ok());
    assert_eq!(entries(&log), vec!["acquired", "released"]);
    assert!(running.await.is_ok());
    assert!(matches!(runtime.run(counter_id()).await, Err(RunError::Layer(_))));
}

/// Lets every task on this current-thread runtime run until it waits.
async fn settle() {
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
}
