use std::convert::Infallible;

use effect_std::{Effect, FiberMap, NoRequirements, RunError, ScopedEffect};

use crate::support::{Gate, Log, Plain, entries, until_interrupted};

type Map = FiberMap<&'static str, u32, &'static str>;

/// Runs `body` with a new map in a scope that closes when it ends, returning the body's value.
fn with_map<A: Send + 'static>(
    body: impl Fn(Map) -> Plain<A, &'static str> + Send + Sync + 'static,
) -> Plain<A, &'static str> {
    Effect::scoped(FiberMap::make().flat_map(move |map: Map| ScopedEffect::from(body(map))))
}

#[tokio::test]
async fn running_under_a_taken_key_interrupts_the_previous_fiber() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_map(move |map| {
        map.run("job", until_interrupted(&fiber_log, "first", &fiber_started), false)
            .zip_right(fiber_started.wait())
            .zip_right(map.run("job", Effect::succeed(2), false))
            .flat_map(|second| second.join())
            .zip(map.size())
    });

    assert_eq!(program.run().await.ok(), Some((2, 0)));
    assert_eq!(entries(&log), vec!["first interrupted"]);
}

#[tokio::test]
async fn only_if_missing_keeps_the_running_fiber() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_map(move |map| {
        let skipped = map
            .run("job", Effect::succeed(2), true)
            .flat_map(|fiber| fiber.await_exit())
            .map(|exit| exit.has_interrupts());
        map.run("job", until_interrupted(&fiber_log, "first", &fiber_started), false)
            .zip_right(fiber_started.wait())
            .zip_right(skipped)
            .zip(map.has(&"job"))
    });

    let (skipped_interrupted, still_running) = program.run().await.expect("the map closes cleanly");
    assert!(still_running);
    assert!(skipped_interrupted);
    assert_eq!(entries(&log), vec!["first interrupted"], "closing the scope stopped the first");
}

#[tokio::test]
async fn remove_interrupts_the_fiber_and_forgets_its_key() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let program = with_map(move |map| {
        let after_remove = map.remove(&"job").zip_right(map.has(&"job")).zip(map.get(&"job"));
        map.run("job", until_interrupted(&fiber_log, "job", &fiber_started), false)
            .zip_right(fiber_started.wait())
            .zip_right(after_remove)
            .map(|(has, fiber)| (has, fiber.is_some()))
    });

    assert_eq!(program.run().await.ok(), Some((false, false)));
    assert_eq!(entries(&log), vec!["job interrupted"]);
}

#[tokio::test]
async fn join_fails_with_the_first_failure() {
    let program = with_map(|map| {
        map.run("failing", Effect::fail("broken"), false).zip_right(map.join()).as_value(0)
    });

    assert!(matches!(program.run().await, Err(RunError::Fail("broken"))));
}

#[tokio::test]
async fn closing_the_map_interrupts_its_fibers_and_ends_join() {
    let (log, started) = (Log::default(), Gate::new());
    let (fiber_log, fiber_started) = (log.clone(), started.clone());
    let map: Plain<Map> = Effect::scoped(FiberMap::make().flat_map(move |map: Map| {
        let running = map
            .run("job", until_interrupted(&fiber_log, "job", &fiber_started), false)
            .zip_right(fiber_started.wait());
        ScopedEffect::from(running.as_value(map))
    }));

    let map = map.run().await.expect("the map closes cleanly");
    assert_eq!(entries(&log), vec!["job interrupted"]);
    assert!(map.join::<NoRequirements>().run().await.is_ok());
    let closed: Plain<bool> =
        map.run::<Infallible, _>("late", Effect::succeed(1), false).as_value(true);
    assert!(matches!(closed.run().await, Err(RunError::Interrupted)));
}
