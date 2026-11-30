use effect_std::{Effect, RunError, SynchronizedRef};

use crate::support::{Gate, Log, Plain, entries, interrupted, joined, now, record, suspended};

#[test]
fn pure_operations_read_and_write_the_value() {
    let cell = SynchronizedRef::make_unsafe(1_i32);

    now(cell.set::<(), _>(2));
    assert_eq!(now(cell.get_and_set::<(), _>(3)), 2);
    now(cell.update::<(), _>(|n| n * 10));
    assert_eq!(now(cell.modify::<_, (), _>(|n| (n + 1, n - 1))), 31);
    assert_eq!(now(cell.get::<(), _>()), 29);
}

#[test]
fn effectful_updates_apply_their_value() {
    let cell = SynchronizedRef::make_unsafe(10_i64);

    now(cell.update_effect::<(), _>(|n| Effect::succeed(n + 1)));
    assert_eq!(now(cell.update_and_get_effect::<(), _>(|n| Effect::succeed(n * 2))), 22);
    assert_eq!(now(cell.get_and_update_effect::<(), _>(|n| Effect::succeed(n - 2))), 22);
    assert_eq!(now(cell.modify_effect::<_, (), _>(|n| Effect::succeed((n, 0)))), 20);
    assert_eq!(now(cell.get::<(), _>()), 0);
}

#[test]
fn modify_some_effect_replaces_the_value_only_when_given_one() {
    let cell = SynchronizedRef::make_unsafe(5_u8);

    let kept = cell.modify_some_effect::<_, (), _>(|_| Effect::succeed(("kept", None::<u8>)));
    assert_eq!(now(kept), "kept");
    assert_eq!(now(cell.get::<(), _>()), 5);
    let replaced = cell.modify_some_effect::<_, (), _>(|n| Effect::succeed((n, Some(n + 1))));
    assert_eq!(now(replaced), 5);
    assert_eq!(now(cell.get::<(), _>()), 6);
}

#[test]
fn a_failing_update_leaves_the_value_unchanged() {
    let cell = SynchronizedRef::make_unsafe(7_u8);
    let failing: Plain<(), &str> = cell.update_effect(|_| Effect::fail("rejected"));

    assert!(matches!(failing.run_sync(), Err(RunError::Fail("rejected"))));
    assert_eq!(now(cell.get::<(), _>()), 7);
    now(cell.update::<(), _>(|n| n + 1));
    assert_eq!(now(cell.get::<(), _>()), 8);
}

#[tokio::test]
async fn effectful_updates_run_one_at_a_time() {
    let log = Log::default();
    let cell = SynchronizedRef::make_unsafe(0_u32);
    let (first_in, release) = (Gate::new(), Gate::new());
    let (first_log, second_log) = (log.clone(), log.clone());
    let (first_entered, first_release) = (first_in.clone(), release.clone());
    let first: Plain<()> = cell.update_effect(move |n| {
        record(&first_log, "first starts")
            .zip_right(first_entered.opening())
            .zip_right(first_release.wait())
            .zip_right(record(&first_log, "first ends"))
            .as_value(n + 1)
    });
    let first = first.run_fork();
    first_in.opened().await;

    let second: Plain<()> =
        cell.update_effect(move |n| record(&second_log, "second starts").as_value(n * 10));
    let second = suspended(second).await;
    assert_eq!(entries(&log), vec!["first starts"]);

    release.open();
    assert!(joined(first).await.is_ok());
    assert!(joined(second).await.is_ok());
    assert_eq!(entries(&log), vec!["first starts", "first ends", "second starts"]);
    assert_eq!(now(cell.get::<(), _>()), 10);
}

#[tokio::test]
async fn an_update_interrupted_while_waiting_never_runs() {
    let log = Log::default();
    let cell = SynchronizedRef::make_unsafe(1_u32);
    let (holding, release) = (Gate::new(), Gate::new());
    let (held, released) = (holding.clone(), release.clone());
    let holder: Plain<()> =
        cell.update_effect(move |n| held.opening().zip_right(released.wait()).as_value(n + 1));
    let holder = holder.run_fork();
    holding.opened().await;

    let waiter_log = log.clone();
    let waiter: Plain<()> =
        cell.update_effect(move |n| record(&waiter_log, "waiter ran").as_value(n * 100));
    let waiter = suspended(waiter).await;
    assert!(matches!(interrupted(waiter).await, Err(RunError::Interrupted)));

    release.open();
    assert!(joined(holder).await.is_ok());
    now(cell.update::<(), _>(|n| n + 1));
    assert_eq!(now(cell.get::<(), _>()), 3);
    assert!(entries(&log).is_empty());
}
