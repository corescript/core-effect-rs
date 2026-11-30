use std::future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_rt::{
    AsyncInRunSyncDefect, Defect, RawAwaitInsideEffectGenDefect, RawContext, RawEffect, RawExit,
    RawReason, RawValue,
};

use crate::support::{fail, failure, run, succeed, success};

fn count_down(n: u64) -> RawEffect {
    if n == 0 {
        return succeed(0_u64);
    }
    RawEffect::unit().flat_map(move |_| count_down(n - 1).map(|value| value))
}

#[tokio::test]
async fn flat_map_passes_each_value_to_the_next_step() {
    let effect = succeed(20_u32).flat_map(|value| {
        let doubled = value.take::<u32>().unwrap_or_default() * 2;
        succeed(doubled + 2)
    });

    assert_eq!(success::<u32>(run(effect).await), 42);
}

#[tokio::test]
async fn deeply_nested_chains_neither_overflow_the_stack_nor_its_drop() {
    let mut effect = succeed(0_u64);
    for _ in 0..1_000_000 {
        effect = effect.flat_map(|value| succeed(value.take::<u64>().unwrap_or_default() + 1));
    }

    assert_eq!(success::<u64>(run(effect).await), 1_000_000);
}

#[tokio::test]
async fn lazily_recursive_effects_run_in_constant_stack() {
    assert_eq!(success::<u64>(run(count_down(200_000)).await), 0);
}

#[tokio::test]
async fn panics_in_user_code_become_defects() {
    let effect = RawEffect::from_fn(|| panic!("broken invariant"));
    let cause = failure(run(effect).await);

    assert!(
        matches!(cause.reasons(), [RawReason::Die(defect)] if defect.message() == "broken invariant")
    );
}

#[tokio::test]
async fn fold_cause_recovers_from_typed_failures() {
    let effect = fail("missing").fold_cause(
        |cause| succeed(format!("recovered from {} reason(s)", cause.reasons().len())),
        |_| succeed(String::from("unexpected")),
    );

    assert_eq!(success::<String>(run(effect).await), "recovered from 1 reason(s)");
}

#[tokio::test]
async fn generators_run_each_yielded_effect_in_order() {
    let effect = RawEffect::generator(|slot| async move {
        let first = slot.yield_effect(succeed(2_u32)).await.take::<u32>().unwrap_or_default();
        let second = slot.yield_effect(succeed(40_u32)).await.take::<u32>().unwrap_or_default();
        RawExit::Success(RawValue::owned(first + second))
    });

    assert_eq!(success::<u32>(run(effect).await), 42);
}

#[tokio::test]
async fn a_failed_yield_ends_the_generator_and_drops_its_locals() {
    struct Guard(Arc<AtomicUsize>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let dropped = Arc::new(AtomicUsize::new(0));
    let reached_end = Arc::new(AtomicUsize::new(0));
    let (dropped_in, reached_in) = (Arc::clone(&dropped), Arc::clone(&reached_end));
    let effect = RawEffect::generator(move |slot| {
        let (dropped, reached) = (Arc::clone(&dropped_in), Arc::clone(&reached_in));
        async move {
            let _guard = Guard(dropped);
            slot.yield_effect(fail("store unavailable")).await;
            reached.fetch_add(1, Ordering::SeqCst);
            RawExit::unit()
        }
    });

    let cause = failure(run(effect).await);
    assert!(cause.has_fails());
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    assert_eq!(reached_end.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn awaiting_a_plain_future_inside_a_generator_is_a_defect() {
    let effect = RawEffect::generator(|_slot| async move {
        future::pending::<()>().await;
        RawExit::unit()
    });

    let cause = failure(run(effect).await);
    assert!(matches!(cause.reasons(), [RawReason::Die(defect)]
        if defect.payload::<RawAwaitInsideEffectGenDefect>().is_some()));
}

#[tokio::test]
async fn locally_changes_the_context_only_inside_its_region() {
    let read = || {
        RawEffect::context().map(|value| {
            let context = value.take::<RawContext>().unwrap_or_default();
            RawValue::owned(context.get_as::<&'static str>("app/Env").map(|env| *env))
        })
    };
    let inner = read().locally(|context| context.insert("app/Env", Arc::new("test")));
    let effect = inner.flat_map(move |inside| {
        let inside = inside.take::<Option<&'static str>>().ok().flatten();
        read().map(move |outside| {
            let outside = outside.take::<Option<&'static str>>().ok().flatten();
            RawValue::owned((inside, outside))
        })
    });

    let observed = success::<(Option<&'static str>, Option<&'static str>)>(run(effect).await);
    assert_eq!(observed, (Some("test"), None));
}

#[test]
fn run_sync_completes_pure_effects_without_a_runtime() {
    let effect =
        succeed(1_u8).flat_map(|value| succeed(value.take::<u8>().unwrap_or_default() + 1));
    assert_eq!(success::<u8>(effect_rt::run_sync(effect, RawContext::empty())), 2);
}

#[test]
fn run_sync_reports_asynchronous_operations_as_defects() {
    let effect = RawEffect::from_future(|| async { RawExit::unit() });
    let cause = failure(effect_rt::run_sync(effect, RawContext::empty()));

    assert!(matches!(cause.reasons(), [RawReason::Die(defect)]
        if defect.payload::<AsyncInRunSyncDefect>().is_some()));
}

#[tokio::test]
async fn a_busy_fiber_yields_so_other_tasks_can_interrupt_it() {
    fn spin() -> RawEffect {
        RawEffect::unit().flat_map(|_| spin())
    }

    let fiber = effect_rt::run_fork(spin(), RawContext::empty());
    tokio::task::yield_now().await;
    fiber.interrupt_fork(None);
    fiber.wait().await;

    let cause = failure(fiber.take_exit().unwrap_or_else(|| RawExit::die(Defect::new("no exit"))));
    assert!(cause.has_interrupts_only());
}

#[tokio::test]
async fn failures_carry_their_typed_value() {
    let cause = failure(run(fail(404_u16)).await);
    let (reasons, _) = cause.into_parts();
    let codes: Vec<u16> = reasons
        .into_iter()
        .filter_map(|reason| match reason {
            RawReason::Fail(failure) => failure.take::<u16>().ok(),
            _ => None,
        })
        .collect();

    assert_eq!(codes, vec![404]);
}
