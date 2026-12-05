use effect_std::{Effect, Effectful, FiberHandle, RunError, RunPolicy, ScopedEffect};

use crate::support::{Gate, Log, Plain, entries, until_interrupted};

type Handle = FiberHandle<u32, &'static str>;

/// Runs `body` with a new handle in a scope that closes when it ends.
fn with_handle<A: Send + 'static>(
    body: impl Fn(Handle) -> Plain<A, &'static str> + Send + Sync + 'static,
) -> Plain<A, &'static str> {
    Effect::scoped(
        FiberHandle::make().flat_map(move |handle: Handle| ScopedEffect::from(body(handle))),
    )
}

#[tokio::test]
async fn running_replaces_the_held_fiber() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_handle(move |handle| {
        handle
            .run(until_interrupted(&fiber_log, "first", &fiber_started), RunPolicy::Replace)
            .zip_right(fiber_started.wait())
            .zip_right(handle.run(Effect::succeed(2), RunPolicy::Replace))
            .flat_map(|second| second.join())
    });

    assert_eq!(program.run().await.ok(), Some(2));
    assert_eq!(entries(&log), vec!["first interrupted"]);
}

#[tokio::test]
async fn keep_existing_leaves_the_held_fiber_running() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_handle(move |handle| {
        handle
            .run(until_interrupted(&fiber_log, "first", &fiber_started), RunPolicy::Replace)
            .zip_right(fiber_started.wait())
            .zip_right(handle.run(Effect::succeed(2), RunPolicy::KeepExisting))
            .flat_map(|skipped| skipped.await_exit())
            .map(|exit| exit.has_interruption())
            .zip(handle.get().map(|fiber| fiber.is_some()))
    });

    let (skipped_interrupted, held) = program.run().await.expect("the handle closes cleanly");
    assert!(skipped_interrupted);
    assert!(held);
    assert_eq!(entries(&log), vec!["first interrupted"]);
}

#[tokio::test]
async fn clear_interrupts_the_held_fiber_without_failing_join() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_handle(move |handle| {
        handle
            .run(until_interrupted(&fiber_log, "held", &fiber_started), RunPolicy::Replace)
            .zip_right(fiber_started.wait())
            .zip_right(handle.clear())
            .zip_right(handle.await_empty())
            .zip_right(handle.get().map(|fiber| fiber.is_none()))
    });

    assert_eq!(program.run().await.ok(), Some(true));
    assert_eq!(entries(&log), vec!["held interrupted"]);
}

#[tokio::test]
async fn join_fails_with_the_held_fiber_failure() {
    let program = with_handle(|handle| {
        handle.run(Effect::fail("broken"), RunPolicy::Replace).zip_right(handle.join()).as_value(0)
    });

    assert!(matches!(program.run().await, Err(RunError::Fail("broken"))));
}
