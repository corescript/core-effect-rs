use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use effect_rt::{
    AsyncInRunSyncDefect, RawCause, RawContext, RawEffect, RawExit, RawFiber, RawValue,
};
use tokio::sync::watch;

/// How long a test waits for something that must happen before deciding it never will.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

pub(crate) fn value<T: Any + Send>(value: T) -> RawValue {
    RawValue::owned(value)
}

/// Runs `effect` synchronously and takes its value as a `T`, failing the test otherwise.
pub(crate) fn now<T: Any>(effect: RawEffect) -> T {
    match effect_rt::run_sync(effect, RawContext::empty()) {
        RawExit::Success(value) => match value.take::<T>() {
            Ok(value) => value,
            Err(defect) => panic!("unexpected value: {defect}"),
        },
        RawExit::Failure(cause) => panic!("expected an immediate success, got {cause:?}"),
    }
}

/// Runs `effect` synchronously and returns its failure, failing the test otherwise.
pub(crate) fn failure_now(effect: RawEffect) -> RawCause {
    match effect_rt::run_sync(effect, RawContext::empty()) {
        RawExit::Success(value) => panic!("expected a failure, got {value:?}"),
        RawExit::Failure(cause) => cause,
    }
}

/// Whether `effect` would have to suspend its fiber.
pub(crate) fn suspends(effect: RawEffect) -> bool {
    match effect_rt::run_sync(effect, RawContext::empty()) {
        RawExit::Failure(cause) => cause.reasons().iter().any(|reason| {
            matches!(reason, effect_rt::RawReason::Die(defect)
                if defect.payload::<AsyncInRunSyncDefect>().is_some())
        }),
        RawExit::Success(_) => false,
    }
}

/// Waits for `fiber` to finish, failing the test after [`PATIENCE`], and takes its exit.
pub(crate) async fn finished(fiber: &RawFiber) -> RawExit {
    let waited = tokio::time::timeout(PATIENCE, fiber.wait()).await;
    assert!(waited.is_ok(), "fiber {} never finished", fiber.id());
    fiber.take_exit().unwrap_or_else(|| panic!("fiber {} has no exit", fiber.id()))
}

/// Starts a fiber that runs `effect` and returns once it has suspended in it: on the
/// current-thread runtime, a fiber that opens a gate and then starts a wait has suspended in
/// that wait by the time the test observes the gate open.
pub(crate) async fn suspended(effect: RawEffect) -> Arc<RawFiber> {
    let (sender, mut opened) = watch::channel(false);
    let entered = RawEffect::from_fn(move || {
        sender.send_replace(true);
        RawExit::unit()
    });
    let fiber = effect_rt::run_fork(entered.zip_right(effect), RawContext::empty());
    let waited = tokio::time::timeout(PATIENCE, opened.wait_for(|open| *open)).await;
    assert!(waited.is_ok(), "the fiber never started");
    fiber
}
