//! The packaged `effect_std` API, used the way a downstream crate would.

use std::convert::Infallible;

use effect_std::{Cause, Concurrency, Defect, Effect, Exit, NoRequirements, RunError};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn effects_fibers_and_runtime_values_cross_threads() {
    assert_send_sync::<Effect<String, String, NoRequirements>>();
    assert_send_sync::<Cause<String>>();
    assert_send_sync::<Exit<u8, String>>();
    assert_send_sync::<RunError<String>>();
}

#[tokio::test]
async fn typed_failures_and_defects_reach_the_caller_as_run_errors() {
    let failed: Effect<u8, String> = Effect::fail(String::from("missing"));
    let died: Effect<u8, String> = Effect::die(Defect::new("bug"));

    assert!(matches!(failed.run().await, Err(RunError::Fail(error)) if error == "missing"));
    assert!(matches!(died.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn a_failure_with_a_defect_bypasses_typed_recovery() {
    let cause = Cause::fail("typed").combine(Cause::die(Defect::new("bug")));
    let recovered: Effect<u8, Infallible> =
        Effect::<u8, &str>::fail_cause(cause).catch(|_| Effect::succeed(0));

    assert!(matches!(recovered.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn generators_and_concurrency_compose() {
    let program: Effect<u32, String> = Effect::generator(|y| async move {
        let values = y
            .run(Effect::for_each(1..=3, |n| Effect::succeed(n * 2), Concurrency::Unbounded))
            .await;
        Ok(values.into_iter().sum())
    });
    assert_eq!(program.run().await.ok(), Some(12));
}
