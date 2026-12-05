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
    assert_eq!(worker.run(Custom(Effect::succeed(42))).await.unwrap(), 42);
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

#[tokio::test]
async fn self_shutdown_does_not_wait_for_its_own_uninterruptible_fiber() {
    let worker = Worker::new("self-shutdown").unwrap();
    let own_worker = worker.clone();
    let cleaned = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed_cleanup = Arc::clone(&cleaned);
    let stopping: Effect<()> = Effect::from_future(move || {
        let own_worker = own_worker.clone();
        async move { own_worker.shutdown().await }
    })
    .uninterruptible()
    .ensuring(Effect::sync(move || {
        observed_cleanup.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    let exit =
        tokio::time::timeout(std::time::Duration::from_secs(1), worker.run_exit(stopping)).await;
    let exit = exit.expect("self-shutdown must return so its own fiber can finish");
    assert!(exit.is_success() || exit.cause().is_some_and(Cause::is_interrupted_only));
    assert!(cleaned.load(std::sync::atomic::Ordering::SeqCst));
    worker.shutdown().await;
}

#[tokio::test]
async fn worker_futures_can_join_non_send_local_tasks() {
    let worker = Worker::new("local-consumer-worker").unwrap();
    let local: Effect<u32> = Effect::from_future(|| async {
        tokio::task::spawn_local(async {
            let answer = std::rc::Rc::new(42);
            tokio::task::yield_now().await;
            *answer
        })
        .await
        .unwrap()
    });
    assert_eq!(worker.run(local).await.unwrap(), 42);
    worker.shutdown().await;
}

#[tokio::test]
async fn captured_worker_contexts_refuse_new_roots_while_shutdown_drains() {
    struct Release(Deferred<()>);
    impl Drop for Release {
        fn drop(&mut self) {
            let _ = self.0.done_sync(Exit::Success(()));
        }
    }

    let worker = Worker::new("context-admission").unwrap();
    let capture: Effect<Context<NoRequirements>> =
        Effect::context_with(|context| Effect::succeed(context.clone()));
    let context = worker.run(capture).await.unwrap();
    let release = Deferred::<()>::new();
    let _release = Release(release.clone());
    let started = Deferred::<()>::new();
    let blocker = started.succeed(()).zip_right(release.wait()).uninterruptible();
    let block_worker = worker.clone();
    let blocked = tokio::spawn(async move { block_worker.run_exit(blocker).await });
    started.wait::<NoRequirements>().run().await.unwrap();

    let watching = Deferred::<()>::new();
    let draining = Deferred::<()>::new();
    let watcher = watching
        .succeed(())
        .zip_right(Effect::<()>::never())
        .ensuring(draining.succeed(()).discard());
    let watch_worker = worker.clone();
    let watched = tokio::spawn(async move { watch_worker.run_exit(watcher).await });
    watching.wait::<NoRequirements>().run().await.unwrap();
    let stop_worker = worker.clone();
    let stopped = tokio::spawn(async move { stop_worker.shutdown().await });
    draining.wait::<NoRequirements>().run().await.unwrap();

    let late = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        Effect::<u32>::succeed(99).run_exit_with(context),
    )
    .await;
    let _ = release.done_sync(Exit::Success(()));
    let _ = blocked.await.unwrap();
    let _ = watched.await.unwrap();
    stopped.await.unwrap();
    assert!(late.unwrap().cause().is_some_and(Cause::has_defect));
}
