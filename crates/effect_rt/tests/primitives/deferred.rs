use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_rt::{FiberId, RawCause, RawDeferred, RawEffect, RawExit};

use crate::support::{failure_now, finished, now, suspended, suspends, value};

#[test]
fn each_waiter_runs_the_completion_anew() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let deferred = RawDeferred::new();
    let completion =
        RawEffect::from_fn(move || RawExit::Success(value(counted.fetch_add(1, Ordering::SeqCst))));

    assert!(!deferred.is_done_unsafe() && deferred.poll_unsafe().is_none());
    assert!(now::<bool>(deferred.complete_with(completion)));
    assert!(!deferred.complete_with_unsafe(RawEffect::unit()));
    assert!(deferred.is_done_unsafe() && deferred.poll_unsafe().is_some());
    assert_eq!((now::<usize>(deferred.await_()), now::<usize>(deferred.await_())), (0, 1));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn waiters_suspend_until_the_deferred_completes() {
    let deferred = RawDeferred::default();
    assert!(suspends(deferred.await_()));
    let waiter = suspended(deferred.await_()).await;

    assert!(
        deferred.complete_with_unsafe(RawEffect::fail_cause(RawCause::interrupt(Some(
            FiberId::new(8)
        ))))
    );
    let exit = finished(&waiter).await;
    assert!(exit.cause().is_some_and(RawCause::has_interrupts_only));
}

#[tokio::test]
async fn an_interrupted_waiter_leaves_the_deferred_incomplete() {
    let deferred = RawDeferred::new();
    let waiter = suspended(deferred.await_()).await;

    waiter.interrupt_fork(None);
    assert!(finished(&waiter).await.is_failure());
    assert!(!deferred.is_done_unsafe());
    assert!(deferred.complete_with_unsafe(RawEffect::die(effect_rt::Defect::new("late"))));
    assert!(failure_now(deferred.await_()).has_dies());
}
