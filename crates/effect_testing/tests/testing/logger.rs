use std::convert::Infallible;

use effect_std::{Effect, Effectful, LogLevel};
use effect_testing::{TestLogger, run_effect_test};

#[test]
fn the_test_logger_captures_entries_with_their_annotations_and_spans() {
    let program = Effect::<(), Infallible>::log_info("cart loaded")
        .annotate_logs("cart", "42")
        .zip_right(Effect::log_warning("low stock").with_log_span("checkout"))
        .zip_right(TestLogger::entries());

    let entries = run_effect_test(program);
    let summary: Vec<_> =
        entries.iter().map(|entry| (entry.level(), entry.message().to_owned())).collect();
    assert_eq!(
        summary,
        vec![
            (LogLevel::Info, String::from("cart loaded")),
            (LogLevel::Warning, String::from("low stock"))
        ]
    );
    assert_eq!(entries[0].annotations().get("cart").map(String::as_str), Some("42"));
    assert_eq!(
        entries[1].spans().first().map(|span| span.label().to_owned()),
        Some(String::from("checkout"))
    );
}

#[test]
fn the_test_logger_captures_debug_entries() {
    let program = Effect::<(), Infallible>::log_debug("detail").zip_right(TestLogger::entries());

    let entries = run_effect_test(program);
    assert_eq!(
        entries.iter().map(|entry| entry.level()).collect::<Vec<_>>(),
        vec![LogLevel::Debug]
    );
}

#[test]
fn clearing_the_test_logger_forgets_earlier_entries() {
    let program = Effect::<(), Infallible>::log_info("before")
        .zip_right(TestLogger::clear())
        .zip_right(Effect::log_info("after"))
        .zip_right(TestLogger::entries());

    let entries = run_effect_test(program);
    assert_eq!(
        entries.iter().map(|entry| entry.message().to_owned()).collect::<Vec<_>>(),
        vec![String::from("after")]
    );
}

#[tokio::test]
async fn the_test_logger_layer_captures_entries_at_every_level_outside_the_test_runtime() {
    let program = Effect::<(), Infallible>::log_trace("trace detail")
        .zip_right(Effect::log_debug("debug detail"))
        .zip_right(TestLogger::entries())
        .provide(TestLogger::layer());

    let entries = program.run_exit().await.into_result().expect("the program succeeds");
    assert_eq!(
        entries.iter().map(|entry| entry.level()).collect::<Vec<_>>(),
        vec![LogLevel::Trace, LogLevel::Debug]
    );
}
