use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{Effect, Has, Layer, NoRequirements, RunError, ScopedEffect, Service, Single};

use crate::support::{Log, entries, record};

#[derive(Debug)]
struct Config {
    url: &'static str,
}

impl Service for Config {
    const ID: &'static str = "test/Config";
}

#[derive(Debug, Clone)]
struct Database {
    url: &'static str,
}

impl Service for Database {
    const ID: &'static str = "test/Database";
}

fn url<R: Has<Database>>() -> Effect<&'static str, String, R> {
    Effect::service::<Database>().map(|database: Arc<Database>| database.url)
}

fn database_layer(
    builds: &Arc<AtomicUsize>,
    log: &Log,
) -> Layer<Single<Database>, String, Single<Config>> {
    let (builds, log) = (Arc::clone(builds), log.clone());
    Layer::scoped(Effect::acquire_release(
        Effect::service::<Config>().map(move |config: Arc<Config>| {
            builds.fetch_add(1, Ordering::SeqCst);
            Database { url: config.url }
        }),
        move |_, _| record(&log, "database closed"),
    ))
}

#[tokio::test]
async fn a_layer_provides_its_service_and_releases_it_afterwards() {
    let (builds, log) = (Arc::new(AtomicUsize::new(0)), Log::default());
    let layer =
        database_layer(&builds, &log).provide(Layer::succeed(Config { url: "postgres://local" }));
    let program = url().zip_left(record(&log, "query done")).provide(layer);

    assert_eq!(program.run().await.ok(), Some("postgres://local"));
    assert_eq!(entries(&log), vec!["query done", "database closed"]);
}

#[tokio::test]
async fn a_layer_shared_by_two_dependents_builds_once() {
    let (builds, log) = (Arc::new(AtomicUsize::new(0)), Log::default());
    let database = database_layer(&builds, &log).provide(Layer::succeed(Config { url: "shared" }));
    let twice = url().zip(url().provide(database.clone()).widen()).provide(database);

    assert_eq!(twice.run().await.ok(), Some(("shared", "shared")));
    assert_eq!(builds.load(Ordering::SeqCst), 1);
    assert_eq!(entries(&log), vec!["database closed"]);
}

#[tokio::test]
async fn fresh_and_local_layers_build_anew() {
    let (builds, log) = (Arc::new(AtomicUsize::new(0)), Log::default());
    let leaf = database_layer(&builds, &log);
    let config = || Layer::succeed(Config { url: "fresh" });
    let shared = leaf.clone().provide(config());
    let fresh = url()
        .zip(url().provide(leaf.clone().fresh().provide(config())).widen())
        .provide(shared.clone());
    assert!(fresh.run().await.is_ok());
    assert_eq!(builds.load(Ordering::SeqCst), 2);

    let local = url().zip(url().provide_local(shared.clone()).widen()).provide(shared);
    assert!(local.run().await.is_ok());
    assert_eq!(builds.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn a_failing_layer_fails_the_effect_it_provides() {
    let failing: Layer<Single<Database>, String> =
        Layer::effect(Effect::fail(String::from("no connection")));
    let program = url().provide(failing);

    assert!(matches!(program.run().await, Err(RunError::Fail(error)) if error == "no connection"));
}

#[tokio::test]
async fn layer_errors_convert_into_the_effect_error_with_provide_with_error() {
    #[derive(Debug, PartialEq, Eq)]
    enum AppError {
        Startup(&'static str),
    }
    impl From<&'static str> for AppError {
        fn from(error: &'static str) -> Self {
            Self::Startup(error)
        }
    }
    let failing: Layer<Single<Config>, &'static str> = Layer::effect(Effect::fail("missing env"));
    let read: Effect<&'static str, AppError, Single<Config>> =
        Effect::service::<Config>().map(|config: Arc<Config>| config.url);

    let result = read.provide_with_error(failing).run().await;
    assert!(matches!(result, Err(RunError::Fail(AppError::Startup("missing env")))));
}

#[tokio::test]
async fn layer_failures_can_be_recovered() {
    let failing: Layer<Single<Config>, &'static str> = Layer::effect(Effect::fail("missing env"));
    let recovered = failing.or_else(Layer::succeed(Config { url: "fallback" }));
    let read: Effect<&'static str, &'static str, Single<Config>> =
        Effect::service::<Config>().map(|config: Arc<Config>| config.url);

    assert_eq!(read.provide(recovered).run().await.ok(), Some("fallback"));
}

#[tokio::test]
async fn built_layers_expose_their_context_in_a_scope() {
    let layer: Layer<Single<Config>> = Layer::succeed(Config { url: "built" });
    let program: Effect<&'static str, Infallible, NoRequirements> = Effect::scoped(
        layer
            .build()
            .flat_map(|context| ScopedEffect::from(Effect::succeed(context.get::<Config>().url))),
    );

    assert_eq!(program.run().await.ok(), Some("built"));
}

#[tokio::test]
async fn a_retried_layer_builds_again_until_it_succeeds_or_the_schedule_ends() {
    let flaky = |attempts: &Arc<AtomicUsize>, failures: usize| -> Layer<Single<Database>, String> {
        let attempts = Arc::clone(attempts);
        Layer::effect(Effect::suspend(move || {
            if attempts.fetch_add(1, Ordering::SeqCst) < failures {
                Effect::fail(String::from("starting"))
            } else {
                Effect::succeed(Database { url: "ready" })
            }
        }))
    };

    let attempts = Arc::new(AtomicUsize::new(0));
    let recovered = url().provide(flaky(&attempts, 2).retry(effect_std::Schedule::recurs(5)));
    assert_eq!(recovered.run().await.ok(), Some("ready"));
    assert_eq!(attempts.load(Ordering::SeqCst), 3);

    let attempts = Arc::new(AtomicUsize::new(0));
    let exhausted = url().provide(flaky(&attempts, 9).retry(effect_std::Schedule::recurs(2)));
    assert!(matches!(exhausted.run().await, Err(RunError::Fail(error)) if error == "starting"));
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
}
