use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::prelude::*;

use crate::support::{Labels, Log, Shouting, Store, entries, record, resource};

#[derive(Debug, Clone, PartialEq, Eq)]
enum OrderError {
    Empty,
    Rejected(u32),
    Invalid(String),
}

fn price(item: u32) -> Effect<u32, OrderError> {
    if item == 0 { Effect::fail(OrderError::Rejected(item)) } else { Effect::succeed(item * 10) }
}

fn total(items: Vec<u32>) -> Effect<u32, OrderError> {
    effect! {
        if items.is_empty() {
            return Err(OrderError::Empty);
        }
        let mut total = 0;
        for item in items.iter().copied() {
            total += yield_!(price(item));
        }
        Ok(total)
    }
}

#[tokio::test]
async fn effect_bodies_run_rust_control_flow_over_yielded_effects() {
    assert_eq!(total(vec![1, 2, 3]).run().await.ok(), Some(60));
    assert!(matches!(total(Vec::new()).run().await, Err(RunError::Fail(OrderError::Empty))));
}

#[tokio::test]
async fn a_failed_yield_or_question_mark_ends_the_body_with_its_failure() {
    assert!(matches!(total(vec![1, 0]).run().await, Err(RunError::Fail(OrderError::Rejected(0)))));

    let parsed: Effect<u32, OrderError> = effect! {
        let count: u32 = "many".parse().map_err(|_| OrderError::Invalid(String::from("many")))?;
        Ok(count)
    };
    assert!(matches!(
        parsed.run().await,
        Err(RunError::Fail(OrderError::Invalid(input))) if input == "many"
    ));
}

#[tokio::test]
async fn yields_work_inside_other_macros_and_through_qualified_paths() {
    let pair: Effect<Vec<u32>> = effect! {
        let first = effect_std::yield_!(Effect::succeed(1));
        Ok(vec![first, yield_!(Effect::succeed(2))])
    };
    assert_eq!(pair.run().await.ok(), Some(vec![1, 2]));
}

#[tokio::test]
async fn captured_variables_are_cloned_for_every_run_and_stay_usable() {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut label = String::from("run");
    let numbered: Effect<String> = effect! {
        let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
        label.push_str(&run.to_string());
        Ok(label)
    };

    assert_eq!(numbered.clone().run().await.ok().as_deref(), Some("run1"));
    assert_eq!(numbered.run().await.ok().as_deref(), Some("run2"));
    label.push('!');
    assert_eq!(label, "run!");
}

#[tokio::test]
async fn names_in_format_strings_are_captured() {
    let name = String::from("Ada");
    let greeting: Effect<String> = effect! { Ok(format!("Hello, {name}")) };

    assert_eq!(greeting.clone().run().await.ok().as_deref(), Some("Hello, Ada"));
    assert_eq!(greeting.run().await.ok().as_deref(), Some("Hello, Ada"));
}

#[tokio::test]
async fn nested_bodies_capture_from_the_body_around_them() {
    let program: Effect<(usize, usize, usize)> = effect! {
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempt = effect! { Ok(attempts.fetch_add(1, Ordering::SeqCst) + 1) };
        let first = yield_!(attempt.clone());
        let second = yield_!(attempt);
        Ok((first, second, attempts.load(Ordering::SeqCst)))
    };
    assert_eq!(program.run().await.ok(), Some((1, 2, 2)));
}

#[tokio::test]
async fn a_span_name_runs_the_body_inside_that_span() {
    let declined: Effect<(), String> = effect! { "checkout",
        yield_!(Effect::<(), String>::fail(String::from("declined")));
        Ok(())
    };
    let exit = declined.run_exit().await;
    let spans: Vec<String> = exit
        .cause()
        .map(|cause| cause.annotations().spans().map(String::from).collect())
        .unwrap_or_default();
    assert_eq!(spans, ["checkout"]);
}

#[tokio::test]
async fn yielding_a_service_type_reads_it_from_the_environment() {
    fn store_name<R: Has<Store>>() -> Effect<&'static str, Infallible, R> {
        effect! {
            let store = yield_!(Store);
            Ok(store.name)
        }
    }
    let program = store_name().provide_service(Store { name: "memory" });
    assert_eq!(program.run().await.ok(), Some("memory"));
}

#[tokio::test]
async fn yielding_a_trait_object_reads_the_trait_service_from_the_environment() {
    fn label<R: Has<dyn Labels>>() -> ScopedEffect<String, Infallible, R> {
        scoped_effect! {
            let labels = yield_!(dyn Labels);
            Ok(labels.label("scoped"))
        }
    }
    let program = Effect::scoped(label()).provide(Shouting.into_layer());
    assert_eq!(program.run().await.ok().as_deref(), Some("SCOPED"));
}

#[tokio::test]
async fn scoped_bodies_release_what_they_acquired_when_they_end() {
    let log = Log::default();
    let program: Effect<(), String> = scoped! {
        let first = yield_!(resource(&log, "a"));
        let second = yield_!(resource(&log, "b"));
        yield_!(record(&log, format!("use {first} {second}")));
        Ok(())
    };
    let program = program.zip_right(record(&log, "after"));

    assert!(program.run().await.is_ok());
    assert_eq!(
        entries(&log),
        ["acquire a", "acquire b", "use a b", "release b", "release a", "after"]
    );
}

#[tokio::test]
async fn scoped_bodies_release_when_they_fail() {
    let log = Log::default();
    let program: Effect<(), String> = scoped! { "failing",
        yield_!(resource(&log, "a"));
        Err(String::from("failed"))
    };

    assert!(matches!(program.run().await, Err(RunError::Fail(error)) if error == "failed"));
    assert_eq!(entries(&log), ["acquire a", "release a"]);
}

fn connection(log: &Log) -> ScopedEffect<&'static str, String> {
    let log = Arc::clone(log);
    scoped_effect! { "connect",
        let connection = yield_!(resource(&log, "connection"));
        yield_!(record(&log, "opened"));
        Ok(connection)
    }
}

#[tokio::test]
async fn scoped_effect_bodies_acquire_into_the_scope_they_run_in() {
    let log = Log::default();
    let program: Effect<&str, String> = scoped! {
        let connection = yield_!(connection(&log));
        yield_!(record(&log, "still open"));
        Ok(connection)
    };

    assert_eq!(program.run().await.ok(), Some("connection"));
    assert_eq!(entries(&log), ["acquire connection", "opened", "still open", "release connection"]);
}
