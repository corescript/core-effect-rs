use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{
    Effect, Effectful, Has, Layer, NoRequirements, RunError, ScopedEffect, Service, Single,
};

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

/// A service declared as a trait, provided as `dyn Clock`.
trait Clock: Send + Sync {
    fn hour(&self) -> u8;
}

impl Service for dyn Clock {
    const ID: &'static str = "test/Clock";
}

struct Noon;

impl Clock for Noon {
    fn hour(&self) -> u8 {
        12
    }
}

fn hour<R: Has<dyn Clock>>() -> Effect<u8, String, R> {
    Effect::service::<dyn Clock>().map(|clock: Arc<dyn Clock>| clock.hour())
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

fn read_url() -> Effect<&'static str, &'static str, Single<Config>> {
    Effect::service::<Config>().map(|config: Arc<Config>| config.url)
}

#[tokio::test]
async fn layer_failures_can_be_recovered() {
    let failing: Layer<Single<Config>, &'static str> = Layer::effect(Effect::fail("missing env"));
    let recovered = failing.or(Layer::succeed(Config { url: "fallback" }));

    assert_eq!(read_url().provide(recovered).run().await.ok(), Some("fallback"));
}

#[tokio::test]
async fn a_lazy_fallback_layer_is_made_only_after_a_failure() {
    let made = Arc::new(AtomicUsize::new(0));
    let fallback = |made: &Arc<AtomicUsize>| {
        let made = Arc::clone(made);
        move || {
            made.fetch_add(1, Ordering::SeqCst);
            Layer::succeed(Config { url: "fallback" })
        }
    };
    let working: Layer<Single<Config>, &'static str> = Layer::succeed(Config { url: "primary" });
    let failing: Layer<Single<Config>, &'static str> = Layer::effect(Effect::fail("missing env"));

    let primary = read_url().provide(working.or_else(fallback(&made)));
    assert_eq!(primary.run().await.ok(), Some("primary"));
    assert_eq!(made.load(Ordering::SeqCst), 0);

    let recovered = read_url().provide(failing.or_else(fallback(&made)));
    assert_eq!(recovered.run().await.ok(), Some("fallback"));
    assert_eq!(made.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn shared_layers_provide_unsized_services() {
    let log = Log::default();
    let release_log = log.clone();
    let succeeded: Layer<Single<dyn Clock>, String> = Layer::succeed_arc(Arc::new(Noon));
    let effected: Layer<Single<dyn Clock>, String> =
        Layer::effect_arc(Effect::sync(|| Arc::new(Noon) as Arc<dyn Clock>));
    let scoped: Layer<Single<dyn Clock>, String> = Layer::scoped_arc(Effect::acquire_release(
        Effect::sync(|| Arc::new(Noon) as Arc<dyn Clock>),
        move |_, _| record(&release_log, "clock released"),
    ));

    assert_eq!(hour().provide(succeeded).run().await.ok(), Some(12));
    assert_eq!(hour().provide(effected).run().await.ok(), Some(12));
    let program = hour().zip_left(record(&log, "read")).provide(scoped);
    assert_eq!(program.run().await.ok(), Some(12));
    assert_eq!(entries(&log), vec!["read", "clock released"]);
}

#[tokio::test]
async fn the_default_layer_provides_nothing() {
    let layer: Layer<NoRequirements, String> = Layer::default();
    let program: Effect<u8, String> = Effect::succeed(1);

    assert_eq!(program.provide(layer).run().await.ok(), Some(1));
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
async fn built_contexts_look_up_unsized_services() {
    let layer: Layer<Single<dyn Clock>> = Layer::succeed_arc(Arc::new(Noon));
    let program: Effect<(u8, Option<u8>, bool), Infallible, NoRequirements> =
        Effect::scoped(layer.build().map(|context| {
            let found = context.try_get::<dyn Clock>().map(Clock::hour);
            (context.get::<dyn Clock>().hour(), found, context.try_get::<Config>().is_none())
        }));

    assert_eq!(program.run().await.ok(), Some((12, Some(12), true)));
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
