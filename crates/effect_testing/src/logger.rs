use std::sync::{Arc, Mutex, PoisonError};

use effect_std::{Defect, Effect, LogEntry, Logger, Reference};

/// A logger that keeps every entry in memory for assertions.
///
/// [`run_effect_test`](crate::run_effect_test) installs one, with the minimum log level lowered so
/// that entries at every level reach it; [`TestLogger::entries`] reads what it captured.
#[derive(Debug, Clone, Default)]
pub struct TestLogger {
    entries: Arc<Mutex<Vec<LogEntry>>>,
}

impl TestLogger {
    /// A logger that has captured nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The entries captured so far, oldest first.
    #[must_use]
    pub fn captured(&self) -> Vec<LogEntry> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Succeeds with the entries the running test's logger captured, oldest first.
    #[must_use]
    pub fn entries<E: Send + Sync + 'static, R: 'static>() -> Effect<Vec<LogEntry>, E, R> {
        Effect::reference::<CurrentTestLogger>().flat_map(|logger| match logger {
            Some(logger) => Effect::sync(move || logger.captured()),
            None => Effect::die(Defect::new("TestLogger::entries ran outside the test runtime")),
        })
    }
}

impl Logger for TestLogger {
    fn log(&self, entry: &LogEntry) {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).push(entry.clone());
    }
}

/// The test logger of the running test, if any.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CurrentTestLogger;

impl Reference for CurrentTestLogger {
    type Value = Option<TestLogger>;
    const ID: &'static str = "effect/testing/TestLogger";

    fn default_value() -> Self::Value {
        None
    }
}
