use std::convert::Infallible;

use effect_std::{Effect, NoRequirements, RunError};

use crate::support::{Gate, Log, entries, record};

type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

#[tokio::test]
async fn restore_inside_an_outer_uninterruptible_region_stays_uninterruptible() {
    let log = Log::default();
    let (entered, release) = (Gate::new(), Gate::new());
    let body: Plain<()> =
        entered.opening().zip_right(release.wait()).zip_right(record(&log, "body finished"));
    let masked = Plain::<()>::uninterruptible_mask(move |restore| restore.apply(body.clone()))
        .uninterruptible();
    let fiber = masked.run_fork();
    entered.opened().await;

    fiber.interrupt_handle().interrupt_now();
    release.open();
    assert!(matches!(fiber.join::<NoRequirements>().run().await, Err(RunError::Interrupted)));
    assert_eq!(entries(&log), vec!["body finished"]);
}

#[tokio::test]
async fn finalizers_observe_how_the_effect_ended() {
    let log = Log::default();
    let (exit_log, error_log, interrupt_log) = (log.clone(), log.clone(), log.clone());
    let failing: Plain<u8, &str> = Effect::fail("bad")
        .on_exit(move |exit| {
            record(&exit_log, if exit.has_fails() { "exit: failed" } else { "exit: other" })
        })
        .on_error(move |cause| {
            record(&error_log, if cause.has_fails() { "error seen" } else { "no error" })
        })
        .on_interrupt(move |_| record(&interrupt_log, "interrupted"));

    assert!(failing.run().await.is_err());
    assert_eq!(entries(&log), vec!["exit: failed", "error seen"]);
}

#[tokio::test]
async fn on_interrupt_runs_when_the_effect_is_interrupted() {
    let log = Log::default();
    let started = Gate::new();
    let interrupt_log = log.clone();
    let effect: Plain<u8> =
        started.opening().zip_right(Effect::never()).on_interrupt(move |interruptors| {
            record(
                &interrupt_log,
                if interruptors.is_empty() { "from outside" } else { "by a fiber" },
            )
        });
    let fiber = effect.run_fork();
    started.opened().await;

    fiber.interrupt_handle().interrupt_now();
    assert!(fiber.join::<NoRequirements>().run().await.is_err());
    assert_eq!(entries(&log), vec!["from outside"]);
}

#[tokio::test]
async fn dropping_a_run_future_interrupts_the_effect_and_runs_its_finalizers() {
    let log = Log::default();
    let (started, finalized) = (Gate::new(), Gate::new());
    let effect: Plain<()> = started
        .opening()
        .zip_right(Effect::never())
        .ensuring(record(&log, "closed").zip_right(finalized.opening()));

    tokio::select! {
        _ = effect.run() => unreachable!("never completes"),
        () = started.opened() => {}
    }
    finalized.opened().await;
    assert_eq!(entries(&log), vec!["closed"]);
}
