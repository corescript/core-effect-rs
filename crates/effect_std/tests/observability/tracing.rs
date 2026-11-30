use std::convert::Infallible;
use std::time::Duration;

use effect_std::{Effect, Exit, FiberId, RunError};

use crate::support::{Gate, Observed, Plain, SpanEvent, on_child, start};

fn event(name: &str, fiber: FiberId, after: Duration, ended: Option<&'static str>) -> SpanEvent {
    SpanEvent { name: name.to_owned(), fiber, at: start() + after, ended }
}

#[tokio::test]
async fn the_tracer_sees_nested_spans_start_and_end_with_their_exits() {
    let observed = Observed::new();
    let second = Duration::from_secs(1);
    let inner: Plain<(), &str> =
        Effect::sleep(2 * second).zip_right(Effect::fail("boom")).with_span("inner");
    let outer = Effect::sleep(second).zip_right(inner).with_span("outer");
    let succeeding: Plain<u8, &str> = Effect::succeed(1).with_span("lookup");

    let result = observed
        .run(on_child(outer.zip_right(Effect::fail("unreachable")).or_else(succeeding)))
        .await;
    let Ok((fiber, exit)) = result else { panic!("the child's exit was lost: {result:?}") };

    assert_eq!(exit.into_result().ok(), Some(1));
    assert_eq!(
        observed.tracer.events(),
        [
            event("outer", fiber, Duration::ZERO, None),
            event("inner", fiber, second, None),
            event("inner", fiber, 3 * second, Some("failed")),
            event("outer", fiber, 3 * second, Some("failed")),
            event("lookup", fiber, 3 * second, None),
            event("lookup", fiber, 3 * second, Some("succeeded")),
        ]
    );
}

#[tokio::test]
async fn an_interrupted_span_still_ends() {
    let observed = Observed::new();
    let started = Gate::new();
    let waiting: Plain<()> = started.opening().zip_right(Effect::never()).with_span("waiting");
    let program: Plain<(FiberId, Exit<(), Infallible>)> =
        waiting.fork_child().flat_map(move |fiber| {
            let id = fiber.id();
            started.wait().zip_right(fiber.interrupt()).map(move |exit| (id, exit))
        });

    let Ok((fiber, exit)) = observed.run(program).await else { panic!("the program failed") };

    assert!(exit.has_interrupts());
    assert_eq!(
        observed.tracer.events(),
        [
            event("waiting", fiber, Duration::ZERO, None),
            event("waiting", fiber, Duration::ZERO, Some("interrupted")),
        ]
    );
}

#[tokio::test]
async fn failures_record_their_spans_with_or_without_a_tracer() {
    let failing: Plain<(), &str> = Effect::fail("boom").with_span("load");
    let spans = |exit: Exit<(), &str>| {
        exit.cause().map(|cause| cause.annotations().spans().map(str::to_owned).collect::<Vec<_>>())
    };

    let traced = Observed::new().run(failing.clone().exit::<Infallible>()).await;
    let untraced = failing.exit::<Infallible>().run().await;

    assert_eq!(traced.ok().and_then(spans), Some(vec![String::from("load")]));
    assert_eq!(untraced.ok().and_then(spans), Some(vec![String::from("load")]));
}

#[tokio::test]
async fn a_failed_run_is_reported_as_a_typed_failure_after_the_span_ends() {
    let observed = Observed::new();
    let failing: Plain<(), &str> = Effect::fail("boom").with_span("load");

    assert!(matches!(observed.run(failing).await, Err(RunError::Fail("boom"))));
    assert_eq!(observed.tracer.events().len(), 2);
}
