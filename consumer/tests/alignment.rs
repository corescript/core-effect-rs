//! Aligned public APIs exercised through the packaged facade.

use std::convert::Infallible;
use std::sync::Arc;

use core_effect::prelude::*;

#[service]
trait Greeting: Send + Sync {
    fn text(&self) -> &'static str;
}

#[derive(Clone)]
struct English;
impl Greeting for English {
    fn text(&self) -> &'static str {
        "hello"
    }
}

#[service]
#[derive(Clone)]
struct Name(&'static str);

#[layer]
struct App(dyn Greeting, Name);

#[effect_fn(requires(dyn Greeting, Name))]
fn greet() -> Effect<String, Infallible, R> {
    let greeting = yield_!(dyn Greeting);
    let name = yield_!(Name);
    Ok(format!("{} {}", greeting.text(), name.0))
}

struct Custom(Effect<u32>);
impl Effectful for Custom {
    type Success = u32;
    type Failure = Infallible;
    type Requirements = NoRequirements;
    type Scope = Unscoped;
    fn into_effect(self) -> Effect<u32> {
        self.0
    }
}

#[test]
fn trait_and_value_services_compose_through_the_packaged_facade() {
    assert_eq!(<dyn Greeting as Service>::ID, concat!(module_path!(), "::Greeting"));
    assert_eq!(Name::ID, concat!(module_path!(), "::Name"));
    let layer: Layer<App> = App::layer(English.into_layer(), Name("Ada").into_layer());
    let runtime = ManagedRuntime::new(layer);
    assert_eq!(runtime.run_sync(greet()).unwrap(), "hello Ada");

    let partial = provide_service!(dyn Greeting => Arc::new(English) as Arc<dyn Greeting>, in: greet(), remaining: [Name]);
    assert_eq!(partial.provide_service(Name("Grace")).run_sync().unwrap(), "hello Grace");
    let provided = provide!([dyn Greeting, Name] => App::layer(English.into_layer(), Name("Lin").into_layer()), in: greet(), remaining: []);
    assert_eq!(provided.run_sync().unwrap(), "hello Lin");
}

#[tokio::test]
async fn trait_context_preserves_shared_service_identity() {
    let service: Arc<dyn Greeting> = Arc::new(English);
    let context = Context::from_arc(Arc::clone(&service));
    assert_eq!(context.get::<dyn Greeting>().text(), "hello");
    assert!(context.try_get::<Name>().is_none());
    let fetched = Effect::<(), Infallible, Single<dyn Greeting>>::service::<dyn Greeting>()
        .run_with(context)
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&service, &fetched));
}

#[effect_fn]
fn default_span() -> Effect<(), &'static str> {
    Err("missing")
}

#[effect_fn(no_span)]
fn no_span() -> Effect<(), &'static str> {
    Err("missing")
}

#[effect_fn]
fn scoped_span() -> ScopedEffect<(), &'static str> {
    Err("missing")
}

#[test]
fn default_and_scoped_function_spans_survive_packaging() {
    let failed = default_span().run_sync_exit();
    assert_eq!(
        failed.cause().unwrap().annotations().spans().collect::<Vec<_>>(),
        [concat!(module_path!(), "::default_span")]
    );
    let failed = Effect::scoped(scoped_span()).run_sync_exit();
    assert_eq!(
        failed.cause().unwrap().annotations().spans().collect::<Vec<_>>(),
        [concat!(module_path!(), "::scoped_span")]
    );
    assert_eq!(no_span().run_sync_exit().cause().unwrap().annotations().spans().count(), 0);
}

#[tokio::test]
async fn custom_effects_run_in_collections_managed_runtime_and_worker() {
    assert_eq!(
        Effect::all(
            [Custom(Effect::succeed(20)), Custom(Effect::succeed(22))],
            Concurrency::Sequential
        )
        .run()
        .await
        .unwrap(),
        [20, 22]
    );
    let worker = Worker::new("consumer-worker").unwrap();
    assert_eq!(worker.run(Custom(Effect::succeed(40)).map(|n| n + 2)).await.unwrap(), 42);
    assert_eq!(worker.label(), "consumer-worker");
    worker.shutdown().await;
    worker.shutdown().await;
}

#[test]
fn runtime_names_and_synchronous_primitives_are_public() {
    let raw = core_effect::rt::Effect::from_fn(core_effect::rt::Exit::unit);
    assert!(matches!(
        core_effect::rt::run_sync(raw, core_effect::rt::Context::empty()),
        core_effect::rt::Exit::Success(_)
    ));
    let deferred = Deferred::<u32>::new();
    assert!(!deferred.is_done_sync());
    assert!(deferred.done_sync(Exit::Success(42)));
    assert_eq!(deferred.poll_sync().unwrap().run_sync().unwrap(), 42);
    let latch = Latch::closed();
    assert!(latch.open_sync());
    assert_eq!(latch.wait::<Infallible, NoRequirements>().run_sync().unwrap(), ());
    let queue = Queue::<u32>::new(1, QueueStrategy::Dropping);
    assert!(queue.offer_sync(42));
    assert!(!queue.offer_sync(7));
    assert_eq!(queue.len::<Infallible, NoRequirements>().run_sync().unwrap(), 1);
}
