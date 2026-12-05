use std::sync::{Arc, Mutex};

use effect_rt::{Defect, Effect, ExecutionStrategy, Exit, FinalizerKey, Scope};
use tokio::sync::Barrier;

use crate::support::{PATIENCE, failure, rendezvous, run};

type Log = Arc<Mutex<Vec<String>>>;

fn finalizer(log: &Log, name: &'static str) -> impl Fn(&Exit) -> Effect + Send + Sync + 'static {
    let log = Arc::clone(log);
    move |exit| {
        let outcome = if exit.is_success() { "success" } else { "failure" };
        let entry = format!("{name}:{outcome}");
        let log = Arc::clone(&log);
        Effect::from_fn(move || {
            log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(entry.clone());
            Exit::unit()
        })
    }
}

fn entries(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

#[tokio::test]
async fn finalizers_run_in_reverse_order_with_the_closing_exit() {
    let log = Log::default();
    let scope = Scope::new(ExecutionStrategy::Sequential);
    let effect = scope
        .add_finalizer(finalizer(&log, "first"))
        .zip_right(scope.add_finalizer(finalizer(&log, "second")))
        .zip_right(scope.close(Exit::die(Defect::new("request failed"))));

    assert!(run(effect).await.is_success());
    assert_eq!(entries(&log), vec!["second:failure", "first:failure"]);
}

#[tokio::test]
async fn a_finalizer_added_to_a_closed_scope_runs_at_once_with_the_closing_exit() {
    let log = Log::default();
    let scope = Scope::new(ExecutionStrategy::Sequential);
    let effect = scope.close(Exit::unit()).zip_right(scope.add_finalizer(finalizer(&log, "late")));

    assert!(run(effect).await.is_success());
    assert_eq!(entries(&log), vec!["late:success"]);
    assert!(scope.is_closed());
}

#[tokio::test]
async fn closing_twice_runs_finalizers_once() {
    let log = Log::default();
    let scope = Scope::new(ExecutionStrategy::Sequential);
    let effect = scope
        .add_finalizer(finalizer(&log, "only"))
        .zip_right(scope.close(Exit::unit()))
        .zip_right(scope.close(Exit::unit()));

    assert!(run(effect).await.is_success());
    assert_eq!(entries(&log), vec!["only:success"]);
}

#[tokio::test]
async fn every_finalizer_runs_and_their_failures_combine() {
    let log = Log::default();
    let scope = Scope::new(ExecutionStrategy::Sequential);
    let effect = scope
        .add_finalizer(finalizer(&log, "outer"))
        .zip_right(scope.add_finalizer(|_| Effect::die(Defect::new("first broke"))))
        .zip_right(scope.add_finalizer(|_| Effect::die(Defect::new("second broke"))))
        .zip_right(scope.close(Exit::unit()));

    let cause = failure(run(effect).await);
    assert_eq!(cause.reasons().len(), 2);
    assert_eq!(entries(&log), vec!["outer:success"]);
}

#[tokio::test]
async fn a_forked_scope_closes_with_its_parent() {
    let log = Log::default();
    let parent = Scope::new(ExecutionStrategy::Sequential);
    let log_in = Arc::clone(&log);
    let effect = parent
        .fork(None)
        .flat_map(move |child| match child.take::<Scope>() {
            Ok(child) => child.add_finalizer(finalizer(&log_in, "child")),
            Err(defect) => Effect::die(defect),
        })
        .zip_right(parent.close(Exit::unit()));

    assert!(run(effect).await.is_success());
    assert_eq!(entries(&log), vec!["child:success"]);
}

#[tokio::test]
async fn parallel_finalizers_run_concurrently() {
    let scope = Scope::new(ExecutionStrategy::Parallel);
    let barrier = Arc::new(Barrier::new(3));
    let meet = move |_: &Exit| rendezvous(&barrier);
    let effect = scope
        .add_finalizer(meet.clone())
        .zip_right(scope.add_finalizer(meet.clone()))
        .zip_right(scope.add_finalizer(meet))
        .zip_right(scope.close(Exit::unit()));

    let closed = tokio::time::timeout(PATIENCE, run(effect)).await;
    assert!(closed.is_ok_and(|exit| exit.is_success()), "the finalizers never met");
}

#[tokio::test]
async fn removed_finalizers_do_not_run() {
    let log = Log::default();
    let scope = Scope::new(ExecutionStrategy::Sequential);
    let scope_in = scope.clone();
    let effect = scope
        .add_finalizer(finalizer(&log, "removed"))
        .flat_map(move |key| {
            if let Ok(Some(key)) = key.take::<Option<FinalizerKey>>() {
                scope_in.remove_finalizer(key);
            }
            Effect::unit()
        })
        .zip_right(scope.close(Exit::unit()));

    assert!(run(effect).await.is_success());
    assert!(entries(&log).is_empty());
}
