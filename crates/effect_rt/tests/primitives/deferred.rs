use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_rt::{Cause, Deferred, Effect, Exit, FiberId};

use crate::support::{failure_now, finished, now, suspended, suspends, value};

#[test]
fn each_waiter_runs_the_completion_anew() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let deferred = Deferred::new();
    let completion =
        Effect::from_fn(move || Exit::Success(value(counted.fetch_add(1, Ordering::SeqCst))));

    assert!(!deferred.is_done() && deferred.poll().is_none());
    assert!(now::<bool>(deferred.complete_with(completion)));
    assert!(!deferred.complete_with_sync(Effect::unit()));
    assert!(deferred.is_done() && deferred.poll().is_some());
    assert_eq!((now::<usize>(deferred.wait()), now::<usize>(deferred.wait())), (0, 1));
    assert_eq!(runs.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn waiters_suspend_until_the_deferred_completes() {
    let deferred = Deferred::default();
    assert!(suspends(deferred.wait()));
    let waiter = suspended(deferred.wait()).await;

    assert!(
        deferred.complete_with_sync(Effect::fail_cause(Cause::interrupt(Some(FiberId::new(8)))))
    );
    let exit = finished(&waiter).await;
    assert!(exit.cause().is_some_and(Cause::is_interrupted_only));
}

#[tokio::test]
async fn an_interrupted_waiter_leaves_the_deferred_incomplete() {
    let deferred = Deferred::new();
    let waiter = suspended(deferred.wait()).await;

    waiter.interrupt_fork(None);
    assert!(finished(&waiter).await.is_failure());
    assert!(!deferred.is_done());
    assert!(deferred.complete_with_sync(Effect::die(effect_rt::Defect::new("late"))));
    assert!(failure_now(deferred.wait()).has_defect());
}
