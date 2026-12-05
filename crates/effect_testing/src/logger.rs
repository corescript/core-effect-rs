use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use effect_std::{
    Context, Defect, Effect, Effectful, Layer, LogEntry, LogLevel, Logger, NoRequirements,
    Reference, references,
};

/// A logger that keeps every entry in memory for assertions.
///
/// [`run_effect_test`](crate::run_effect_test) installs one, and [`TestLogger::layer`] installs
/// another, each with the minimum log level lowered so that entries at every level reach it;
/// [`TestLogger::entries`] reads what the running test's logger captured.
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

    /// A layer sending log entries at every level to a new test logger.
    pub fn layer<E, In>() -> Layer<NoRequirements, E, In> {
        Layer::succeed_context(Self::new().installed_in(&Context::empty()))
    }

    /// `context` with this logger receiving entries at every level.
    pub(crate) fn installed_in(
        &self,
        context: &Context<NoRequirements>,
    ) -> Context<NoRequirements> {
        context
            .with_reference::<references::Logger>(Arc::new(self.clone()))
            .with_reference::<CurrentTestLogger>(Some(self.clone()))
            .with_reference::<references::MinimumLogLevel>(LogLevel::All)
    }

    /// The entries captured so far, oldest first.
    #[must_use]
    pub fn captured(&self) -> Vec<LogEntry> {
        self.lock().clone()
    }

    /// Succeeds with the entries the running test's logger captured, oldest first.
    pub fn entries<E: Send + Sync + 'static, R: 'static>() -> Effect<Vec<LogEntry>, E, R> {
        Self::with_current(|logger| logger.captured())
    }

    /// Forgets the entries the running test's logger captured so far.
    pub fn clear<E: Send + Sync + 'static, R: 'static>() -> Effect<(), E, R> {
        Self::with_current(|logger| logger.lock().clear())
    }

    fn with_current<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        f: impl Fn(&Self) -> A + Send + Sync + Clone + 'static,
    ) -> Effect<A, E, R> {
        Effect::reference::<CurrentTestLogger>().flat_map(move |logger| match logger {
            Some(logger) => {
                let f = f.clone();
                Effect::sync(move || f(&logger))
            }
            None => Effect::die(Defect::new("the TestLogger was used outside the test runtime")),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Vec<LogEntry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Logger for TestLogger {
    fn log(&self, entry: &LogEntry) {
        self.lock().push(entry.clone());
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
