//! Logging through the packaged `effect_std`, the way a downstream crate captures its entries.

use std::sync::{Arc, Mutex, PoisonError};

use effect_std::{
    Context, Effect, Effectful, LogEntry, LogLevel, LogMessage, LogSpan, Logger, TraceSpan,
};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn log_records_cross_threads() {
    assert_send_sync::<LogEntry>();
    assert_send_sync::<LogMessage>();
    assert_send_sync::<LogSpan>();
    assert_send_sync::<TraceSpan>();
}

#[derive(Default)]
struct Capture(Mutex<Vec<LogEntry>>);

impl Logger for Capture {
    fn log(&self, entry: &LogEntry) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(entry.clone());
    }
}

#[tokio::test]
async fn a_provided_logger_receives_annotated_entries_at_or_above_the_minimum_level() {
    let capture = Arc::new(Capture::default());
    let context =
        Context::empty().with_reference::<effect_std::references::Logger>(capture.clone());
    let program: Effect<()> = Effect::log_debug("hidden")
        .zip_right(Effect::log_warning("slow response"))
        .annotate_logs("request", 42);

    assert_eq!(program.provide_context(context).run().await.ok(), Some(()));
    let entries = capture.0.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let logged: Vec<_> = entries
        .iter()
        .map(|entry| (entry.level(), entry.message(), entry.annotations().get("request").cloned()))
        .collect();
    assert_eq!(logged, [(LogLevel::Warning, "slow response", Some(String::from("42")))]);
}
