use std::sync::Arc;
use std::time::Duration;

use effect_rt::{ForkOptions, RawContext, RawEffect, RawExit, RawFiber, RawValue};

use crate::support::{Gate, Log, entries, fail, failure, finished, record, run, succeed, success};

fn join_fiber(value: RawValue) -> RawEffect {
    match value.take::<Arc<RawFiber>>() {
        Ok(fiber) => fiber.join(),
        Err(defect) => RawEffect::die(defect),
    }
}

#[tokio::test]
async fn joining_a_child_returns_its_value() {
    let effect = succeed(5_u8).fork(ForkOptions::new()).flat_map(join_fiber);
    assert_eq!(success::<u8>(run(effect).await), 5);
}

#[tokio::test]
async fn joining_a_failed_child_fails_with_its_cause() {
    let effect = fail("child failed").fork(ForkOptions::new()).flat_map(join_fiber);
    assert!(failure(run(effect).await).has_fails());
}

#[tokio::test]
async fn a_parent_exit_interrupts_its_children_and_waits_for_their_finalizers() {
    let log = Log::default();
    let finalizer =
        RawEffect::sleep(Duration::from_millis(20)).zip_right(record(&log, "child finalized"));
    let child = RawEffect::never().ensuring(finalizer);
    let parent = child.fork(ForkOptions::new()).zip_right(record(&log, "parent done"));

    assert!(run(parent).await.is_success());
    assert_eq!(entries(&log), vec!["parent done", "child finalized"]);
}

#[tokio::test]
async fn daemon_children_outlive_their_parent() {
    let log = Log::default();
    let release = Gate::new();
    let child = release.wait().zip_right(record(&log, "daemon done"));
    let parent_log = log.clone();
    let parent = child.fork_daemon(ForkOptions::new()).flat_map(move |daemon| {
        record(&parent_log, "parent done").zip_right(RawEffect::once(RawExit::Success(daemon)))
    });

    let daemon = success::<Arc<RawFiber>>(run(parent).await);
    assert!(!daemon.is_done());
    release.open();
    assert!(finished(&daemon).await.is_success());
    assert_eq!(entries(&log), vec!["parent done", "daemon done"]);
}

#[tokio::test]
async fn children_inherit_the_context_but_cannot_change_their_parents() {
    let read = || {
        RawEffect::context().map(|value| {
            let context = value.take::<RawContext>().unwrap_or_default();
            RawValue::owned(context.get_as::<u8>("app/Level").map(|level| *level))
        })
    };
    let child = read().locally(|context| context.insert("app/Level", Arc::new(2_u8)));
    let effect = child
        .fork(ForkOptions::new())
        .flat_map(join_fiber)
        .flat_map(move |child_saw| {
            let child_saw = child_saw.take::<Option<u8>>().ok().flatten();
            read().map(move |parent_sees| {
                let parent_sees = parent_sees.take::<Option<u8>>().ok().flatten();
                RawValue::owned((child_saw, parent_sees))
            })
        })
        .locally(|context| context.insert("app/Level", Arc::new(1_u8)));

    assert_eq!(success::<(Option<u8>, Option<u8>)>(run(effect).await), (Some(2), Some(1)));
}

#[tokio::test(flavor = "current_thread")]
async fn start_immediately_runs_the_child_before_the_parent_continues() {
    let log = Log::default();
    let child = record(&log, "child started").zip_right(RawEffect::never());
    let parent = child
        .fork(ForkOptions::new().with_start_immediately(true))
        .zip_right(record(&log, "parent continued"));

    assert!(run(parent).await.is_success());
    assert_eq!(entries(&log), vec!["child started", "parent continued"]);
}

#[tokio::test]
async fn interrupting_a_disconnected_effect_returns_without_waiting_for_it() {
    let log = Log::default();
    let (entered, release, cleaned_up) = (Gate::new(), Gate::new(), Gate::new());
    let cleanup =
        release.wait().zip_right(record(&log, "cleanup done")).zip_right(cleaned_up.opening());
    let disconnected =
        entered.opening().zip_right(RawEffect::never()).ensuring(cleanup).disconnect();
    let fiber = effect_rt::run_fork(disconnected, RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(None);
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert!(entries(&log).is_empty());

    release.open();
    cleaned_up.opened().await;
    assert_eq!(entries(&log), vec!["cleanup done"]);
}

#[tokio::test]
async fn polling_reports_completion_without_consuming_the_exit() {
    let fiber = effect_rt::run_fork(succeed(3_u8), RawContext::empty());
    fiber.wait().await;

    assert!(fiber.poll_exit().is_some_and(|exit| exit.is_success()));
    assert_eq!(fiber.take_exit().map(success::<u8>), Some(3));
}
