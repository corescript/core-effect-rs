use std::io::{self, Write};

use crate::observability::entry::LogEntry;

/// Receives the entries logging effects such as [`Effect::log`](crate::Effect::log) produce.
///
/// The running fiber's logger is the [`references::Logger`](crate::references::Logger)
/// reference, [`StderrLogger`] by default; provide another through a context to send entries
/// elsewhere or to capture them in tests. A logger is called synchronously on the logging fiber,
/// and only for entries at or above
/// [`MinimumLogLevel`](crate::references::MinimumLogLevel), so it should return quickly.
///
/// ```
/// use std::sync::{Arc, Mutex};
/// use effect_std::{Context, Effect, Effectful, LogEntry, Logger, references};
///
/// #[derive(Default)]
/// struct Capture(Mutex<Vec<String>>);
///
/// impl Logger for Capture {
///     fn log(&self, entry: &LogEntry) {
///         let line = format!("{} {}", entry.level(), entry.message());
///         self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(line);
///     }
/// }
///
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let capture = Arc::new(Capture::default());
/// let context = Context::empty().with_reference::<references::Logger>(capture.clone());
/// let program: Effect<()> = Effect::log("cart loaded").zip_right(Effect::log_debug("detail"));
///
/// assert_eq!(program.provide_context(context).run().await.ok(), Some(()));
/// assert_eq!(*capture.0.lock().unwrap(), ["INFO cart loaded"]);
/// # });
/// ```
pub trait Logger: Send + Sync + 'static {
    /// Records `entry`.
    fn log(&self, entry: &LogEntry);
}

/// The default [`Logger`]: writes each entry to standard error as one line, in the logfmt form
/// [`LogEntry`] displays as.
///
/// A failed write is ignored: a logger has nowhere to report it.
#[derive(Debug, Clone, Copy, Default)]
pub struct StderrLogger;

impl Logger for StderrLogger {
    fn log(&self, entry: &LogEntry) {
        drop(writeln!(io::stderr().lock(), "{entry}"));
    }
}
