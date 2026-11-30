use effect_rt::{Defect, FiberId, RawContext, RawEffect};

use crate::support::{Gate, Log, entries, fail, failure, finished, record, run, succeed, success};

#[tokio::test]
async fn interrupting_a_suspended_fiber_records_who_interrupted() {
    let entered = Gate::new();
    let fiber =
        effect_rt::run_fork(entered.opening().zip_right(RawEffect::never()), RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(99)));
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert_eq!(cause.interruptors().into_iter().collect::<Vec<_>>(), vec![FiberId::new(99)]);
}

#[tokio::test]
async fn uninterruptible_regions_finish_before_interruption_takes_effect() {
    let log = Log::default();
    let (entered, release) = (Gate::new(), Gate::new());
    let region = entered.opening().zip_right(release.wait()).zip_right(record(&log, "region done"));
    let effect = region.uninterruptible().zip_right(record(&log, "after region"));
    let fiber = effect_rt::run_fork(effect, RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(1)));
    release.open();
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert_eq!(entries(&log), vec!["region done"]);
}

#[tokio::test]
async fn restore_returns_to_the_enclosing_interruptibility() {
    let log = Log::default();
    let (entered, release) = (Gate::new(), Gate::new());
    let body =
        entered.opening().zip_right(release.wait()).zip_right(record(&log, "restored body done"));
    let masked = RawEffect::uninterruptible_mask(move |restore| restore.apply(body.clone()));
    let fiber = effect_rt::run_fork(masked.uninterruptible(), RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(1)));
    release.open();
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert_eq!(entries(&log), vec!["restored body done"]);
}

#[tokio::test]
async fn restore_inside_an_interruptible_fiber_is_interruptible() {
    let log = Log::default();
    let entered = Gate::new();
    let body = entered.opening().zip_right(RawEffect::never());
    let after = record(&log, "unreachable");
    let masked = RawEffect::uninterruptible_mask(move |restore| {
        restore.apply(body.clone()).zip_right(after.clone())
    });
    let fiber = effect_rt::run_fork(masked, RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(1)));
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert!(entries(&log).is_empty());
}

#[tokio::test]
async fn ensuring_runs_asynchronous_finalizers_to_completion_on_interruption() {
    let log = Log::default();
    let (entered, release) = (Gate::new(), Gate::new());
    let finalizer = release.wait().zip_right(record(&log, "flushed"));
    let effect = entered.opening().zip_right(RawEffect::never()).ensuring(finalizer);
    let fiber = effect_rt::run_fork(effect, RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(1)));
    release.open();
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert_eq!(entries(&log), vec!["flushed"]);
}

#[tokio::test]
async fn failure_handlers_do_not_run_for_an_interrupted_interruptible_fiber() {
    let log = Log::default();
    let entered = Gate::new();
    let handler_log = log.clone();
    let guarded = entered
        .opening()
        .zip_right(RawEffect::never())
        .catch_cause(move |_| record(&handler_log, "handler ran"));
    let fiber = effect_rt::run_fork(guarded, RawContext::empty());
    entered.opened().await;

    fiber.interrupt_fork(Some(FiberId::new(1)));
    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert!(entries(&log).is_empty());
}

#[tokio::test]
async fn dropping_a_run_future_interrupts_the_fiber_and_runs_its_finalizers() {
    let log = Log::default();
    let entered = Gate::new();
    let finalizer = RawEffect::yield_now().zip_right(record(&log, "closed"));
    let effect = entered.opening().zip_right(RawEffect::never()).ensuring(finalizer);

    let mut running = Box::pin(effect_rt::run(effect, RawContext::empty()));
    tokio::select! {
        _ = &mut running => unreachable!("never completes"),
        () = entered.opened() => {}
    }
    let fiber = running.fiber().cloned().expect("polling started the fiber");
    drop(running);

    let cause = failure(finished(&fiber).await);
    assert!(cause.has_interrupts_only());
    assert_eq!(entries(&log), vec!["closed"]);
}

#[tokio::test]
async fn a_failing_finalizer_adds_its_cause_to_the_original_failure() {
    let finalizer = RawEffect::die(Defect::new("finalizer broke"));
    let cause = failure(run(fail("request failed").ensuring(finalizer)).await);

    assert!(cause.has_fails() && cause.has_dies());
}

#[tokio::test]
async fn ensuring_keeps_the_success_value() {
    let log = Log::default();
    let effect = succeed(7_u8).ensuring(record(&log, "finalized"));

    assert_eq!(success::<u8>(run(effect).await), 7);
    assert_eq!(entries(&log), vec!["finalized"]);
}

#[tokio::test]
async fn interrupt_fails_with_the_current_fiber_as_interruptor() {
    let cause = failure(run(RawEffect::interrupt()).await);

    assert!(cause.has_interrupts_only());
    assert_eq!(cause.interruptors().len(), 1);
}
