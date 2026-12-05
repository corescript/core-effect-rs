use std::convert::Infallible;

use effect_std::{
    CloseableScope, Effect, Effectful, ExecutionStrategy, Exit, NoRequirements, RunError, Scope,
    ScopedEffect,
};

use crate::support::{Gate, Log, entries, record};

type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

fn resource(log: &Log, name: &'static str) -> ScopedEffect<&'static str, &'static str> {
    let (acquire_log, release_log) = (log.clone(), log.clone());
    Effect::acquire_release(
        record(&acquire_log, format!("acquire {name}")).as_value(name),
        move |name, exit| {
            let outcome = if exit.is_success() { "success" } else { "failure" };
            record(&release_log, format!("release {name} after {outcome}"))
        },
    )
}

#[tokio::test]
async fn scoped_resources_are_released_in_reverse_order_when_the_scope_closes() {
    let log = Log::default();
    let use_log = log.clone();
    let program: Plain<&str, &str> =
        Effect::scoped(resource(&log, "a").zip_right(resource(&log, "b")).flat_map(move |name| {
            ScopedEffect::from(record(&use_log, format!("use {name}")).as_value(name))
        }));

    assert_eq!(program.run().await.ok(), Some("b"));
    assert_eq!(
        entries(&log),
        vec![
            "acquire a",
            "acquire b",
            "use b",
            "release b after success",
            "release a after success"
        ]
    );
}

#[tokio::test]
async fn finalizers_see_the_failure_that_closed_the_scope() {
    let log = Log::default();
    let failing =
        resource(&log, "a").flat_map(|_| ScopedEffect::from(Effect::<&str, &str>::fail("broken")));

    assert!(matches!(Effect::scoped(failing).run().await, Err(RunError::Fail("broken"))));
    assert_eq!(entries(&log), vec!["acquire a", "release a after failure"]);
}

#[tokio::test]
async fn interruption_releases_scoped_resources() {
    let log = Log::default();
    let started = Gate::new();
    let waiting = started.clone();
    let program: Plain<&str, &str> = Effect::scoped(
        resource(&log, "a")
            .flat_map(move |_| ScopedEffect::from(waiting.opening().zip_right(Effect::never()))),
    );
    let fiber = program.run_fork();
    started.opened().await;

    fiber.interrupt_handle().interrupt_now();
    assert!(matches!(fiber.join::<NoRequirements>().run().await, Err(RunError::Interrupted)));
    assert_eq!(entries(&log), vec!["acquire a", "release a after failure"]);
}

#[tokio::test]
async fn acquire_use_release_releases_after_use() {
    let log = Log::default();
    let (use_log, release_log) = (log.clone(), log.clone());
    let program: Plain<usize> = Effect::acquire_use_release(
        Effect::succeed("file"),
        move |name| record(&use_log, format!("use {name}")).as_value(name.len()),
        move |name, exit| record(&release_log, format!("close {name}: {}", exit.is_success())),
    );

    assert_eq!(program.run().await.ok(), Some(4));
    assert_eq!(entries(&log), vec!["use file", "close file: true"]);
}

#[tokio::test]
async fn fibers_forked_into_a_scope_are_interrupted_when_it_closes() {
    let log = Log::default();
    let started = Gate::new();
    let child: Plain<()> =
        started.opening().zip_right(Effect::never()).ensuring(record(&log, "child stopped"));
    let waiting = started.clone();
    let program: Plain<()> =
        Effect::scoped(child.fork_scoped().flat_map(move |_| ScopedEffect::from(waiting.wait())));

    assert!(program.run().await.is_ok());
    assert_eq!(entries(&log), vec!["child stopped"]);
}

#[tokio::test]
async fn a_closeable_scope_runs_finalizers_added_through_its_scope() {
    let log = Log::default();
    let finalizer_log = log.clone();
    let program: Plain<()> =
        CloseableScope::make(ExecutionStrategy::Sequential).flat_map(move |closeable| {
            let scope: &Scope = closeable.scope();
            scope
                .add_finalizer(record(&finalizer_log, "first"))
                .zip_right(scope.add_finalizer(record(&finalizer_log, "second")))
                .zip_right(closeable.close(Exit::succeed(())))
        });

    assert!(program.run().await.is_ok());
    assert_eq!(entries(&log), vec!["second", "first"]);
}

#[tokio::test]
async fn a_closeable_scope_made_outside_any_effect_lends_and_converts_into_its_scope() {
    let log = Log::default();
    let closeable = CloseableScope::new(ExecutionStrategy::Sequential);
    let borrowed: &Scope = closeable.as_ref();
    let registered: Plain<()> = borrowed
        .add_finalizer(record(&log, "first"))
        .zip_right(closeable.scope().add_finalizer(record(&log, "second")));
    assert!(registered.run().await.is_ok());

    let shared: Scope = closeable.clone().into();
    let third: Plain<()> = shared.add_finalizer(record(&log, "third"));
    assert!(third.run().await.is_ok());
    assert!(entries(&log).is_empty());

    assert!(closeable.close::<Infallible, NoRequirements>(Exit::succeed(())).run().await.is_ok());
    assert_eq!(entries(&log), vec!["third", "second", "first"]);
}

#[tokio::test]
async fn scoped_generators_acquire_and_use_resources() {
    let log = Log::default();
    let acquire = resource(&log, "conn");
    let use_log = log.clone();
    let program: Plain<usize, &str> = Effect::scoped(ScopedEffect::generator(move |y| {
        let (acquire, use_log) = (acquire.clone(), use_log.clone());
        async move {
            let conn = y.scoped(acquire).await;
            y.run(record(&use_log, format!("query {conn}"))).await;
            Ok(conn.len())
        }
    }));

    assert_eq!(program.run().await.ok(), Some(4));
    assert_eq!(entries(&log), vec!["acquire conn", "query conn", "release conn after success"]);
}
