use std::convert::Infallible;

use effect_std::{Effect, Effectful, FiberSet, NoRequirements, RunError, ScopedEffect};

use crate::support::{Gate, Log, Plain, entries, until_interrupted};

/// Runs `body` with a new set in a scope that closes when it ends, returning the set.
fn with_set<E: Clone + Send + Sync + 'static>(
    body: impl Fn(FiberSet<(), E>) -> Plain<(), E> + Send + Sync + 'static,
) -> Plain<FiberSet<(), E>, E> {
    Effect::scoped(
        FiberSet::make().flat_map(move |set: FiberSet<(), E>| {
            ScopedEffect::from(body(set.clone()).as_value(set))
        }),
    )
}

#[tokio::test]
async fn closing_the_scope_interrupts_every_fiber_in_the_set() {
    let (log, first, second) = (Log::default(), Gate::new(), Gate::new());
    let (fiber_log, started) = (log.clone(), (first.clone(), second.clone()));
    let set = with_set::<Infallible>(move |set| {
        set.run(until_interrupted(&fiber_log, "first", &started.0))
            .zip_right(set.run(until_interrupted(&fiber_log, "second", &started.1)))
            .zip_right(started.0.wait())
            .zip_right(started.1.wait())
    });

    let set = set.run().await.expect("the scope closes cleanly");
    let mut interrupted = entries(&log);
    interrupted.sort();
    assert_eq!(interrupted, vec!["first interrupted", "second interrupted"]);
    assert_eq!(set.len::<Infallible, _>().run().await.ok(), Some(0));
    assert_eq!(set.is_empty::<Infallible, _>().run().await.ok(), Some(true));
}

#[tokio::test]
async fn join_fails_with_the_first_failure_without_taking_it_from_the_fiber() {
    type Joined = (Result<(), &'static str>, Result<(), &'static str>);
    let program: Plain<Joined> =
        Effect::scoped(FiberSet::make().flat_map(|set: FiberSet<(), &'static str>| {
            let joined = set
                .run(Effect::fail("broken"))
                .flat_map(move |fiber| set.join().result().zip(fiber.join().result()));
            ScopedEffect::from(joined)
        }));

    assert_eq!(program.run().await.ok(), Some((Err("broken"), Err("broken"))));
}

#[tokio::test]
async fn join_succeeds_once_the_set_closes_and_interruptions_do_not_fail_it() {
    let (log, started) = (Log::default(), Gate::new());
    let fiber_started = started.clone();
    let set = with_set::<&str>(move |set| {
        set.run(until_interrupted(&log, "worker", &fiber_started))
            .zip_right(fiber_started.wait())
            .zip_right(set.clear())
    });

    let set = set.run().await.expect("the scope closes cleanly");
    assert!(set.join::<NoRequirements>().run().await.is_ok());
}

#[tokio::test]
async fn a_finished_fiber_leaves_the_set() {
    let program: Plain<(usize, usize)> =
        Effect::scoped(FiberSet::make().flat_map(|set: FiberSet<u32, Infallible>| {
            let finished = set.run(Effect::succeed(7)).flat_map(|fiber| fiber.join());
            let sizes = finished.zip_right(set.len()).zip(set.await_empty().zip_right(set.len()));
            ScopedEffect::from(sizes)
        }));

    assert_eq!(program.run().await.ok(), Some((0, 0)));
}

#[tokio::test]
async fn is_empty_reports_whether_the_set_holds_a_fiber() {
    let program: Plain<(bool, (bool, bool))> =
        Effect::scoped(FiberSet::make().flat_map(|set: FiberSet<u32, Infallible>| {
            let (started, release) = (Gate::new(), Gate::new());
            let before = set.is_empty();
            let running = set
                .run(started.opening().zip_right(release.wait()).as_value(7))
                .zip_right(started.wait())
                .zip_right(set.is_empty());
            let finished = release.opening().zip_right(set.await_empty()).zip_right(set.is_empty());
            ScopedEffect::from(before.zip(running.zip(finished)))
        }));

    assert_eq!(program.run().await.ok(), Some((true, (false, true))));
}

#[tokio::test]
async fn running_in_a_closed_set_gives_an_interrupted_fiber() {
    let set = with_set::<Infallible>(|_| Effect::unit()).run().await.expect("set");
    let fiber = set.run::<Infallible, _>(Effect::succeed(())).run().await.expect("fiber");

    assert!(matches!(fiber.join().run().await, Err(RunError::Interrupted)));
}
