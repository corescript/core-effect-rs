use std::collections::BTreeMap;
use std::time::Duration;

use effect_std::{Effect, Effectful, LogSpan};

use crate::support::{Observed, Plain, on_child, start};

fn annotations(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect()
}

#[tokio::test]
async fn annotations_apply_to_entries_inside_the_annotated_effect_only() {
    let observed = Observed::new();
    let program: Plain<()> = Effect::log("inside")
        .annotate_logs("request", 42)
        .annotate_logs("user", "ada")
        .zip_right(Effect::log("outside"));

    assert_eq!(observed.run(program).await.ok(), Some(()));
    let entries = observed.logger.entries();
    assert_eq!(entries[0].annotations(), &annotations(&[("request", "42"), ("user", "ada")]));
    assert_eq!(entries[1].annotations(), &BTreeMap::new());
}

#[tokio::test]
async fn the_innermost_annotation_of_a_key_wins() {
    let observed = Observed::new();
    let program: Plain<()> = Effect::log("retry")
        .annotate_logs("attempt", 2)
        .annotate_logs("attempt", 1)
        .zip_right(Effect::log("first").annotate_logs("attempt", 1));

    assert_eq!(observed.run(program).await.ok(), Some(()));
    let entries = observed.logger.entries();
    assert_eq!(entries[0].annotations(), &annotations(&[("attempt", "2")]));
    assert_eq!(entries[1].annotations(), &annotations(&[("attempt", "1")]));
}

#[tokio::test]
async fn log_spans_start_on_the_clock_and_list_innermost_first() {
    let observed = Observed::new();
    let inner: Plain<()> = Effect::sleep(Duration::from_secs(3))
        .zip_right(Effect::log("inside"))
        .with_log_span("inner");
    let program = Effect::sleep(Duration::from_secs(2))
        .zip_right(inner)
        .with_log_span("outer")
        .zip_right(Effect::log("after"));

    assert_eq!(observed.run(program).await.ok(), Some(()));
    let entries = observed.logger.entries();
    assert_eq!(
        entries[0].spans(),
        [LogSpan::new("inner", start() + Duration::from_secs(2)), LogSpan::new("outer", start()),]
    );
    assert_eq!(entries[0].timestamp(), start() + Duration::from_secs(5));
    assert!(entries[1].spans().is_empty());
}

#[tokio::test]
async fn forked_children_inherit_annotations_and_log_spans() {
    let observed = Observed::new();
    let logging: Plain<()> = Effect::log("child");
    let program = on_child(logging).annotate_logs("request", 7).with_log_span("handler");

    let child = observed.run(program).await.ok().map(|(id, _)| id);
    let entries = observed.logger.entries();
    assert_eq!(Some(entries[0].fiber_id()), child);
    assert_eq!(entries[0].annotations(), &annotations(&[("request", "7")]));
    assert_eq!(entries[0].spans(), [LogSpan::new("handler", start())]);
}
