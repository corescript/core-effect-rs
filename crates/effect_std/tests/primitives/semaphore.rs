use std::sync::Arc;

use effect_std::{Defect, Effect, Has, PartitionedSemaphore, RunError, Semaphore, Service};

use crate::support::{
    Gate, Log, Plain, entries, interrupted, joined, now, record, suspended, suspends,
};

/// Whether `permits` permits are free now: runs a guarded effect without waiting.
fn free(semaphore: &Semaphore, permits: usize) -> bool {
    now(semaphore.with_permits_if_available::<_, (), _>(permits, Effect::unit())).is_some()
}

#[tokio::test]
async fn with_permits_holds_its_permits_while_the_effect_runs() {
    let semaphore = Semaphore::make_unsafe(2);
    let (holding, release) = (Gate::new(), Gate::new());
    let holder: Plain<()> = semaphore.with_permits(2, holding.opening().zip_right(release.wait()));
    let holder = holder.run_fork();
    holding.opened().await;

    assert!(!free(&semaphore, 1));
    assert!(suspends(semaphore.with_permits(1, Plain::<()>::unit())));
    release.open();
    assert!(joined(holder).await.is_ok());
    assert!(free(&semaphore, 2));
}

#[test]
fn with_permits_releases_after_failures_and_defects() {
    let semaphore = Semaphore::make_unsafe(1);
    let failing: Plain<(), &str> = semaphore.with_permits(1, Effect::fail("no"));
    let dying: Plain<()> = semaphore.with_permits(1, Effect::die(Defect::new("bug")));

    assert!(matches!(failing.run_sync(), Err(RunError::Fail("no"))));
    assert!(matches!(dying.run_sync(), Err(RunError::Defect(_))));
    assert!(free(&semaphore, 1));
}

#[tokio::test]
async fn with_permits_releases_when_its_effect_is_interrupted() {
    let semaphore = Semaphore::make_unsafe(1);
    let holder = suspended(semaphore.with_permits(1, Plain::<()>::never())).await;

    assert!(matches!(interrupted(holder).await, Err(RunError::Interrupted)));
    assert!(free(&semaphore, 1));
}

#[tokio::test]
async fn a_fiber_interrupted_while_waiting_takes_no_permits() {
    let log = Log::default();
    let semaphore = Semaphore::make_unsafe(1);
    let (holding, release) = (Gate::new(), Gate::new());
    let holder: Plain<()> = semaphore.with_permits(1, holding.opening().zip_right(release.wait()));
    let holder = holder.run_fork();
    holding.opened().await;

    let waiter: Plain<()> = semaphore.with_permits(1, record(&log, "waiter ran"));
    let waiter = suspended(waiter).await;
    assert!(matches!(interrupted(waiter).await, Err(RunError::Interrupted)));
    release.open();
    assert!(joined(holder).await.is_ok());
    assert!(free(&semaphore, 1));
    assert!(entries(&log).is_empty());
}

#[tokio::test]
async fn the_effect_runs_with_the_callers_interruptibility() {
    let log = Log::default();
    let semaphore = Semaphore::make_unsafe(1);
    let (inside, release) = (Gate::new(), Gate::new());
    let body: Plain<()> =
        inside.opening().zip_right(release.wait()).zip_right(record(&log, "body finished"));
    let guarded = semaphore.with_permits(1, body).uninterruptible().run_fork();
    inside.opened().await;

    guarded.interrupt_handle().interrupt_now();
    release.open();
    assert!(matches!(joined(guarded).await, Err(RunError::Interrupted)));
    assert_eq!(entries(&log), vec!["body finished"]);
    assert!(free(&semaphore, 1));
}

#[test]
fn take_release_and_resize_count_free_permits() {
    let semaphore = Semaphore::make_unsafe(3);
    assert_eq!(now(semaphore.take::<(), _>(2)), 2);
    assert!(!free(&semaphore, 2));
    assert_eq!(now(semaphore.release::<(), _>(1)), 2);

    now(semaphore.resize::<(), _>(1));
    assert!(!free(&semaphore, 1));
    assert_eq!(now(semaphore.release::<(), _>(1)), 1);
    assert!(suspends(semaphore.take::<(), _>(2)));
}

#[tokio::test]
async fn resizing_up_admits_waiters() {
    let semaphore = Semaphore::make_unsafe(1);
    let waiter = suspended(semaphore.take::<(), _>(2)).await;

    now(semaphore.resize::<(), _>(2));
    assert_eq!(joined(waiter).await.ok(), Some(2));
}

struct Greeting(&'static str);

impl Service for Greeting {
    const ID: &'static str = "test/Greeting";
}

fn greet<R: Has<Greeting>>(semaphore: &Semaphore) -> Effect<&'static str, (), R> {
    semaphore
        .with_permits(1, Effect::service::<Greeting>().map(|greeting: Arc<Greeting>| greeting.0))
}

#[tokio::test]
async fn with_permits_preserves_the_effects_requirements() {
    let semaphore = Semaphore::make_unsafe(1);
    let provided = greet(&semaphore).provide_service(Greeting("hello"));
    assert_eq!(provided.run().await.ok(), Some("hello"));
}

#[test]
fn with_permits_if_available_skips_the_effect_when_permits_are_taken() {
    let log = Log::default();
    let semaphore = Semaphore::make_unsafe(1);
    now(semaphore.take::<(), _>(1));

    let skipped = semaphore.with_permits_if_available::<_, (), _>(1, record(&log, "ran"));
    assert_eq!(now(skipped), None);
    assert!(entries(&log).is_empty());
}

#[tokio::test]
async fn partitions_share_one_pool_of_permits() {
    let partitioned: PartitionedSemaphore<&str> = now(Semaphore::make_partitioned::<_, (), _>(2));
    let (holding, release) = (Gate::new(), Gate::new());
    let holder: Plain<()> =
        partitioned.with_permits("a", 2, holding.opening().zip_right(release.wait()));
    let holder = holder.run_fork();
    holding.opened().await;

    assert!(suspends(partitioned.with_permits("b", 1, Plain::<()>::unit())));
    let waiter = suspended(partitioned.with_permits("b", 1, Plain::<u8>::succeed(1))).await;
    release.open();
    assert!(joined(holder).await.is_ok());
    assert_eq!(joined(waiter).await.ok(), Some(1));
}

#[tokio::test]
async fn released_permits_go_round_robin_between_partitions() {
    let log = Log::default();
    let partitioned: PartitionedSemaphore<&str> = now(Semaphore::make_partitioned::<_, (), _>(1));
    let (holding, release) = (Gate::new(), Gate::new());
    let holder: Plain<()> =
        partitioned.with_permits("holder", 1, holding.opening().zip_right(release.wait()));
    let holder = holder.run_fork();
    holding.opened().await;

    let a1 = suspended(partitioned.with_permits("a", 1, record(&log, "a1"))).await;
    let a2 = suspended(partitioned.with_permits("a", 1, record(&log, "a2"))).await;
    let b1 = suspended(partitioned.with_permits("b", 1, record(&log, "b1"))).await;
    release.open();
    for fiber in [holder, a1, a2, b1] {
        assert!(joined(fiber).await.is_ok());
    }
    assert_eq!(entries(&log), vec!["a1", "b1", "a2"]);
}

#[tokio::test]
async fn an_interrupted_partition_waiter_returns_the_permits_it_received() {
    let partitioned: PartitionedSemaphore<u8> = now(Semaphore::make_partitioned::<_, (), _>(2));
    let (holding, release) = (Gate::new(), Gate::new());
    let holder: Plain<()> =
        partitioned.with_permits(0, 1, holding.opening().zip_right(release.wait()));
    let holder = holder.run_fork();
    holding.opened().await;

    let waiter = suspended(partitioned.with_permits(1, 2, Plain::<()>::unit())).await;
    assert!(matches!(interrupted(waiter).await, Err(RunError::Interrupted)));
    release.open();
    assert!(joined(holder).await.is_ok());
    assert!(now(partitioned.with_permits(2, 2, Effect::<bool, ()>::succeed(true))));
}
