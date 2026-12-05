use effect_rt::{Effect, Exit, PartitionedSemaphore, Semaphore};

use crate::support::{finished, now, suspended, suspends, value};

fn constant(text: &'static str) -> Effect {
    Effect::from_fn(move || Exit::Success(value(text)))
}

#[test]
fn permits_are_counted_through_take_release_and_resize() {
    let semaphore = Semaphore::new(3);
    assert_eq!(now::<usize>(semaphore.take(2)), 2);
    assert_eq!(semaphore.available(), 1);
    assert_eq!(semaphore.release_sync(1), 2);
    assert_eq!(now::<usize>(semaphore.release(1)), 3);

    semaphore.resize_sync(1);
    assert_eq!(semaphore.available(), 1);
    now::<()>(semaphore.resize(4));
    assert_eq!(semaphore.available(), 4);
}

#[test]
fn with_permits_if_available_runs_the_fallback_when_permits_are_taken() {
    let semaphore = Semaphore::new(1);
    let attempt = || semaphore.with_permits_if_available(1, constant("ran"), constant("skipped"));

    assert_eq!(now::<&str>(attempt()), "ran");
    assert_eq!(now::<usize>(semaphore.take(1)), 1);
    assert_eq!(now::<&str>(attempt()), "skipped");
    assert_eq!(semaphore.available(), 0);
}

#[tokio::test]
async fn an_interrupted_waiter_takes_no_permits() {
    let semaphore = Semaphore::new(2);
    assert_eq!(now::<usize>(semaphore.take(1)), 1);
    let waiter = suspended(semaphore.with_permits(2, Effect::unit())).await;

    waiter.interrupt_fork(None);
    assert!(finished(&waiter).await.is_failure());
    assert_eq!(semaphore.available(), 1);
}

#[tokio::test]
async fn partitioned_releases_go_to_waiters_before_the_pool() {
    let semaphore = PartitionedSemaphore::new(2);
    assert_eq!(semaphore.capacity(), 2);
    now::<()>(semaphore.take("a", 2));
    assert!(suspends(semaphore.take("b", 1)));
    let waiter = suspended(semaphore.take("b", 1)).await;

    assert_eq!(semaphore.release_sync(2), 1);
    assert!(finished(&waiter).await.is_success());
    assert_eq!(semaphore.available(), 1);
}

#[tokio::test]
async fn a_partitioned_waiter_interrupted_gives_back_what_it_received() {
    let semaphore = PartitionedSemaphore::new(3);
    now::<()>(semaphore.take("held", 1));
    let waiter = suspended(semaphore.with_permits("greedy", 3, Effect::unit())).await;
    assert_eq!(semaphore.available(), 0);

    waiter.interrupt_fork(None);
    assert!(finished(&waiter).await.is_failure());
    assert_eq!(semaphore.available(), 2);
    assert_eq!(semaphore.release_sync(1), 3);
}

#[test]
fn asking_a_partitioned_semaphore_for_more_than_it_has_never_completes() {
    let semaphore = PartitionedSemaphore::new(1);
    assert!(suspends(semaphore.take(0_u8, 2)));
    assert_eq!(semaphore.available(), 1);
}

#[tokio::test]
async fn requests_for_several_permits_in_different_partitions_cannot_deadlock() {
    let semaphore = PartitionedSemaphore::new(2);
    now::<()>(semaphore.take("holder", 2));
    let first = suspended(semaphore.with_permits("a", 2, Effect::unit())).await;
    let second = suspended(semaphore.with_permits("b", 2, Effect::unit())).await;

    assert_eq!(semaphore.release_sync(2), 0);
    assert!(finished(&first).await.is_success());
    assert!(finished(&second).await.is_success());
    assert_eq!(semaphore.available(), 2);
}
