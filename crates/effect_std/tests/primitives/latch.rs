use effect_std::{Effect, Latch, RunError};

use crate::support::{Log, Plain, entries, interrupted, joined, now, record, suspended, suspends};

#[test]
fn an_open_latch_lets_fibers_through_without_suspending() {
    let latch = Latch::new(true);
    now(latch.wait::<(), _>());
    assert_eq!(now(latch.when_open::<_, (), _>(Effect::succeed("through"))), "through");
}

#[test]
fn opened_and_closed_create_latches_in_that_state() {
    now(Latch::opened().wait::<(), _>());
    assert!(suspends(Latch::closed().wait::<(), _>()));

    let closed = Latch::closed();
    assert!(closed.open_sync());
    now(closed.wait::<(), _>());
    assert!(!Latch::opened().open_sync());
}

#[tokio::test]
async fn a_closed_latch_holds_fibers_until_it_opens() {
    let latch = Latch::new(false);
    assert!(suspends(latch.wait::<(), _>()));
    let first = suspended(latch.wait::<(), _>()).await;
    let second = suspended(latch.when_open::<_, (), _>(Effect::succeed(2_u8))).await;

    assert!(now(latch.open::<(), _>()));
    assert!(!latch.open_sync());
    assert!(joined(first).await.is_ok());
    assert_eq!(joined(second).await.ok(), Some(2));
}

#[test]
fn closing_reports_whether_the_latch_was_open() {
    let latch = Latch::new(true);
    assert!(now(latch.close::<(), _>()));
    assert!(!latch.close_sync());
    assert!(suspends(latch.wait::<(), _>()));
}

#[tokio::test]
async fn release_lets_current_waiters_through_without_opening() {
    let latch = Latch::new(false);
    let waiter = suspended(latch.wait::<(), _>()).await;

    assert!(now(latch.release::<(), _>()));
    assert!(joined(waiter).await.is_ok());
    assert!(suspends(latch.wait::<(), _>()));

    assert!(latch.open_sync());
    assert!(!now(latch.release::<(), _>()));
}

#[tokio::test]
async fn an_interrupted_waiter_never_runs_its_effect() {
    let log = Log::default();
    let latch = Latch::new(false);
    let guarded: Plain<()> = latch.when_open(record(&log, "ran"));
    let waiter = suspended(guarded).await;

    assert!(matches!(interrupted(waiter).await, Err(RunError::Interrupted)));
    assert!(latch.open_sync());
    assert!(entries(&log).is_empty());
}

#[test]
fn make_creates_a_fresh_latch_each_run() {
    let make: Plain<Latch> = Latch::make(false);
    let (first, second) = (now(make.clone()), now(make));

    assert!(first.open_sync());
    assert!(suspends(second.wait::<(), _>()));
}
