use std::convert::Infallible;

use effect_std::{Cause, Defect, Effect, Effectful, Exit, FiberId, RunError};

use crate::support::{Log, entries, record};

fn fail_and_die() -> Effect<u8, &'static str> {
    Effect::fail_cause(Cause::fail("typed").combine(Cause::die(Defect::new("bug"))))
}

#[tokio::test]
async fn catch_recovers_from_typed_failures() {
    let recovered: Effect<usize, String> =
        Effect::<usize, &str>::fail("missing").catch(|error| Effect::succeed(error.len()));
    assert_eq!(recovered.run().await.ok(), Some(7));
}

#[tokio::test]
async fn catch_recovers_when_the_failure_comes_with_an_interruption() {
    let cause = Cause::fail("missing").combine(Cause::interrupt(Some(FiberId::new(1))));
    let recovered: Effect<u8, Infallible> =
        Effect::<u8, &str>::fail_cause(cause).catch(|_| Effect::succeed(1));
    assert_eq!(recovered.run().await.ok(), Some(1));
}

#[tokio::test]
async fn a_failure_with_a_defect_bypasses_catch() {
    let log = Log::default();
    let handler_log = log.clone();
    let effect: Effect<u8, String> =
        fail_and_die().catch(move |_| record(&handler_log, "handled").as_value(0));

    let Err(RunError::Defect(cause)) = effect.run().await else { panic!("expected a defect") };
    assert!(entries(&log).is_empty());
    assert!(cause.defects().any(|defect| defect.payload::<&str>() == Some(&"typed")));
    assert!(cause.defects().any(|defect| defect.message() == "bug"));
}

#[tokio::test]
async fn catch_defect_and_catch_cause_handle_what_catch_does_not() {
    let by_defect = fail_and_die()
        .map(usize::from)
        .catch_defect(|defect| Effect::succeed(defect.message().len()));
    let by_cause: Effect<usize, Infallible> =
        fail_and_die().map(usize::from).catch_cause(|cause| Effect::succeed(cause.reasons().len()));

    assert_eq!(by_defect.run().await.ok(), Some(3));
    assert_eq!(by_cause.run().await.ok(), Some(2));
}

#[tokio::test]
async fn catch_if_handles_only_matching_failures() {
    let effect = |code: u16| -> Effect<&'static str, u16> {
        Effect::fail(code).catch_if(|code| *code == 404, |_| Effect::succeed("not found"))
    };
    assert_eq!(effect(404).run().await.ok(), Some("not found"));
    assert!(matches!(effect(500).run().await, Err(RunError::Fail(500))));
}

#[tokio::test]
async fn error_channel_transformations() {
    let failing = || Effect::<u8, &str>::fail("bad");

    assert!(matches!(failing().map_error(str::len).run().await, Err(RunError::Fail(3))));
    assert_eq!(failing().or(Effect::<u8, ()>::succeed(9)).run().await.ok(), Some(9));
    assert_eq!(failing().result::<Infallible>().run().await.ok(), Some(Err("bad")));
    assert_eq!(failing().option::<Infallible>().run().await.ok(), Some(None));
    assert!(failing().exit::<Infallible>().run().await.is_ok_and(|exit| exit.has_failure()));
    assert_eq!(failing().flip().run().await.ok(), Some("bad"));
    assert!(failing().ignore::<Infallible>().run().await.is_ok());
    assert!(matches!(failing().or_die::<Infallible>().run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn sandbox_exposes_the_cause_and_unsandbox_restores_it() {
    let sandboxed = fail_and_die().sandbox();
    let exit: Exit<u8, Cause<&str>> = sandboxed.clone().run_exit().await;
    assert!(
        matches!(exit, Exit::Failure(cause) if cause.first_error().is_some_and(Cause::has_defect))
    );

    let restored = sandboxed.unsandbox().run_exit().await;
    assert!(restored.has_failure() && restored.has_defect());
}

#[tokio::test]
async fn tap_error_observes_without_recovering() {
    let log = Log::default();
    let tap_log = log.clone();
    let effect: Effect<u8, &str> =
        Effect::fail("bad").tap_error(move |_| record(&tap_log, "observed"));

    assert!(matches!(effect.run().await, Err(RunError::Fail("bad"))));
    assert_eq!(entries(&log), vec!["observed"]);
}

#[tokio::test]
async fn run_errors_classify_the_cause() {
    let interrupted: Effect<u8, &str> = Effect::interrupt();
    let died: Effect<u8, &str> = Effect::die(Defect::new("bug"));

    assert!(matches!(interrupted.run().await, Err(RunError::Interrupted)));
    assert!(matches!(died.run().await, Err(RunError::Defect(_))));
}
