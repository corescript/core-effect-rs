//! The packaged `effect_rt` runtime, used the way a downstream crate would.

use effect_rt::{
    Context as RawContext, Effect as RawEffect, Exit as RawExit, Failure as RawFailure,
    Reason as RawReason, Value as RawValue,
};

#[test]
fn raw_effects_run_synchronously_from_the_packaged_runtime() {
    let effect = RawEffect::from_fn(|| RawExit::Success(RawValue::owned(41_u32)))
        .map(|value| RawValue::owned(value.take::<u32>().unwrap_or_default() + 1));

    let exit = effect_rt::run_sync(effect, RawContext::empty());
    assert!(matches!(exit, RawExit::Success(value) if value.downcast_ref::<u32>() == Some(&42)));
}

#[tokio::test]
async fn failures_keep_their_typed_value_across_a_fiber() {
    let effect = RawEffect::from_fn(|| RawExit::fail(RawFailure::new("not found")));
    let exit = effect_rt::run(effect, RawContext::empty()).await;

    let reasons = exit.cause().map(|cause| cause.reasons().to_vec()).unwrap_or_default();
    assert!(matches!(reasons.as_slice(), [RawReason::Fail(failure)]
        if failure.downcast_ref::<&str>() == Some(&"not found")));
}
