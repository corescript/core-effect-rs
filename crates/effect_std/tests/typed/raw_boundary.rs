use effect_std::runtime::{
    Effect as RawEffect, Exit as RawExit, Failure as RawFailure, Value as RawValue,
};
use effect_std::{Effect, Effectful, RunError, TypeMismatchDefect};

#[tokio::test]
async fn typed_effects_round_trip_through_the_raw_layer() {
    let typed: Effect<u32, String> = Effect::succeed(41).map(|n| n + 1);
    let raw: RawEffect = typed.into_raw();
    let back: Effect<u32, String> = Effect::from_raw(raw);

    assert_eq!(back.run().await.ok(), Some(42));
}

#[tokio::test]
async fn a_value_of_the_wrong_type_at_the_boundary_is_a_type_mismatch_defect() {
    let raw = RawEffect::from_fn(|| RawExit::Success(RawValue::owned("not a number")));
    let asserted: Effect<u32, String> = Effect::from_raw(raw);

    let Err(RunError::Defect(cause)) = asserted.run().await else { panic!("expected a defect") };
    let mismatch =
        cause.defects().find_map(|defect| defect.payload::<TypeMismatchDefect>().copied());
    assert_eq!(mismatch.map(|mismatch| mismatch.actual()), Some("&str"));
}

#[tokio::test]
async fn a_failure_of_the_wrong_type_at_the_boundary_is_a_type_mismatch_defect() {
    let raw = RawEffect::from_fn(|| RawExit::fail(RawFailure::new(404_u16)));
    let asserted: Effect<u32, String> = Effect::from_raw(raw);

    let Err(RunError::Defect(cause)) = asserted.run().await else { panic!("expected a defect") };
    assert!(cause.defects().any(|defect| defect.payload::<TypeMismatchDefect>().is_some()));
    assert!(!cause.has_failure());
}
