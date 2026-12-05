use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{Cause, Defect, Deferred, Effect, Effectful, Exit, FiberId, RunError};

use crate::support::{Gate, Plain, interrupted, joined, now, suspended, suspends};

#[tokio::test]
async fn every_waiter_receives_the_value_once_it_arrives() {
    let deferred = Deferred::<u8, String>::new();
    let first = suspended(deferred.wait()).await;
    let second = suspended(deferred.wait()).await;

    assert!(now(deferred.succeed::<(), _>(7)));
    assert!(!now(deferred.succeed::<(), _>(8)));
    assert_eq!(joined(first).await.ok(), Some(7));
    assert_eq!(joined(second).await.ok(), Some(7));
    assert!(now(deferred.is_done::<(), _>()));
    assert!(matches!(now(deferred.poll::<(), _>()), Some(Exit::Success(7))));
}

#[test]
fn an_incomplete_deferred_suspends_waiters_and_a_complete_one_does_not() {
    let deferred = Deferred::<&str>::new();
    assert!(suspends(deferred.wait()));
    assert!(now(deferred.poll::<(), _>()).is_none());
    assert!(!now(deferred.is_done::<(), _>()));

    assert!(deferred.done_sync(Exit::succeed("ready")));
    assert_eq!(now(deferred.wait()), "ready");
}

#[test]
fn synchronous_checks_see_the_completion_without_running_an_effect() {
    let deferred = Deferred::<u8, String>::default();
    assert!(!deferred.is_done_sync());
    assert!(deferred.poll_sync().is_none());

    assert!(deferred.done_sync(Exit::fail(String::from("boom"))));
    assert!(deferred.is_done_sync());
    let completion = deferred.poll_sync().expect("the deferred has completed");
    assert!(matches!(completion.run_sync(), Err(RunError::Fail(e)) if e == "boom"));
    assert!(!deferred.done_sync(Exit::succeed(1)));
}

#[test]
fn failures_reach_every_waiter() {
    let failed = Deferred::<u8, String>::new();
    assert!(now(failed.fail::<(), _>(String::from("boom"))));
    for _ in 0..2 {
        assert!(matches!(failed.wait().run_sync(), Err(RunError::Fail(e)) if e == "boom"));
    }

    let caused = Deferred::<u8, String>::new();
    let cause = Cause::fail(String::from("typed")).combine(Cause::interrupt(None));
    assert!(now(caused.fail_cause::<(), _>(cause)));
    assert!(matches!(caused.wait().run_sync(), Err(RunError::Fail(e)) if e == "typed"));

    let died = Deferred::<u8, String>::new();
    assert!(now(died.die::<(), _>(Defect::new("bug"))));
    assert!(matches!(died.wait().run_sync(), Err(RunError::Defect(_))));
}

#[test]
fn interruption_completes_the_deferred_for_every_waiter() {
    let deferred = Deferred::<u8>::new();
    assert!(now(deferred.interrupt_with::<(), _>(FiberId::new(41))));

    let exit = deferred.wait().run_sync_exit();
    let interruptors = exit.cause().map(Cause::interruptors).unwrap_or_default();
    assert_eq!(interruptors.into_iter().collect::<Vec<_>>(), vec![FiberId::new(41)]);
    assert!(!now(deferred.interrupt::<(), _>()));
}

#[tokio::test]
async fn interrupt_records_the_completing_fiber() {
    let deferred = Deferred::<u8>::new();
    let completer = deferred.interrupt::<(), _>().run_fork();
    let completer_id = completer.id();
    assert_eq!(joined(completer).await.ok(), Some(true));

    let exit = deferred.wait().run_exit().await;
    let interruptors = exit.cause().map(Cause::interruptors).unwrap_or_default();
    assert_eq!(interruptors.into_iter().collect::<Vec<_>>(), vec![completer_id]);
}

#[test]
fn done_completes_with_an_exit() {
    let deferred = Deferred::<u8, &str>::new();
    assert!(now(deferred.done::<(), _>(Exit::fail("no"))));
    assert!(!deferred.done_sync(Exit::succeed(1)));
    assert!(matches!(deferred.wait().run_sync(), Err(RunError::Fail("no"))));
}

#[test]
fn complete_runs_the_effect_once_and_shares_its_outcome() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let effect: Plain<usize> = Effect::sync(move || counted.fetch_add(1, Ordering::SeqCst) + 1);
    let deferred = Deferred::<usize>::new();

    assert!(now(deferred.complete::<(), _>(effect.clone())));
    assert!(!now(deferred.complete::<(), _>(effect)));
    assert_eq!((now(deferred.wait()), now(deferred.wait())), (1, 1));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[test]
fn complete_with_runs_the_effect_for_each_waiter() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let effect: Plain<usize> = Effect::sync(move || counted.fetch_add(1, Ordering::SeqCst) + 1);
    let deferred = Deferred::<usize>::new();

    assert!(now(deferred.complete_with::<(), _>(effect)));
    assert_eq!((now(deferred.wait()), now(deferred.wait())), (1, 2));
}

#[tokio::test]
async fn interrupting_the_completing_effect_completes_with_the_interruption() {
    let deferred = Deferred::<u8>::new();
    let started = Gate::new();
    let completing: Plain<bool> = deferred.complete(started.opening().zip_right(Effect::never()));
    let completer = completing.run_fork();
    started.opened().await;

    assert!(matches!(interrupted(completer).await, Err(RunError::Interrupted)));
    assert!(matches!(deferred.wait().run_sync(), Err(RunError::Interrupted)));
}

#[tokio::test]
async fn an_interrupted_waiter_leaves_the_deferred_untouched() {
    let deferred = Deferred::<u8>::new();
    let waiter = suspended(deferred.wait()).await;

    assert!(matches!(interrupted(waiter).await, Err(RunError::Interrupted)));
    assert!(!now(deferred.is_done::<(), _>()));
    assert!(now(deferred.succeed::<(), _>(3)));
    assert_eq!(now(deferred.wait()), 3);
}

#[test]
fn make_creates_a_fresh_deferred_each_run() {
    let make: Plain<Deferred<u8>> = Deferred::make();
    let (first, second) = (now(make.clone()), now(make));

    assert!(now(first.succeed::<(), _>(1)));
    assert!(!now(second.is_done::<(), _>()));
}
