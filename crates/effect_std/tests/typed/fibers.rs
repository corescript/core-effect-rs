use std::convert::Infallible;

use effect_std::{Effect, Effectful, Exit, NoRequirements, RunError};

use crate::support::{Gate, Log, entries, record};

type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

#[tokio::test]
async fn a_forked_child_joins_with_its_value_or_failure() {
    let joined: Plain<u8> = Effect::succeed(3).fork_child().flat_map(|fiber| fiber.join());
    let failed: Plain<u8, &str> =
        Effect::<u8, &str>::fail("child").fork_child().flat_map(|fiber| fiber.join());

    assert_eq!(joined.run().await.ok(), Some(3));
    assert!(matches!(failed.run().await, Err(RunError::Fail("child"))));
}

#[tokio::test]
async fn interrupting_a_child_returns_its_interrupted_exit_after_its_finalizers() {
    let log = Log::default();
    let started = Gate::new();
    let child: Plain<u8> =
        started.opening().zip_right(Effect::never()).ensuring(record(&log, "child finalized"));
    let program: Plain<Exit<u8, Infallible>> =
        child.fork_child().flat_map(move |fiber| started.wait().zip_right(fiber.interrupt()));

    let exit = program.run().await.ok();
    assert!(exit.is_some_and(|exit| exit.has_interruption()));
    assert_eq!(entries(&log), vec!["child finalized"]);
}

#[tokio::test]
async fn a_shared_fiber_joins_many_times() {
    let program: Plain<(u8, u8)> = Effect::succeed(7).fork_child().flat_map(|fiber| {
        let shared = fiber.into_shared();
        shared.join().zip(shared.join())
    });
    assert_eq!(program.run().await.ok(), Some((7, 7)));
}

#[tokio::test]
async fn polling_reports_completion_without_taking_the_result() {
    let fiber = Plain::<u8>::succeed(1).run_fork();
    let handle = fiber.interrupt_handle();
    let joined = fiber.join::<NoRequirements>().run().await;

    assert_eq!(joined.ok(), Some(1));
    assert!(handle.is_done());
    let polled = handle.poll::<Infallible, NoRequirements>().run().await.ok().flatten();
    assert!(polled.is_some_and(|exit| exit.is_success()));
}

#[tokio::test]
async fn an_interrupt_handle_stops_a_fiber_from_outside() {
    let started = Gate::new();
    let fiber =
        started.opening::<Infallible, NoRequirements>().zip_right(Effect::<u8>::never()).run_fork();
    started.opened().await;

    fiber.interrupt_handle().interrupt_now();
    assert!(matches!(fiber.join::<NoRequirements>().run().await, Err(RunError::Interrupted)));
}
