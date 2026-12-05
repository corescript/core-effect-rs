use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, LazyLock};
use std::time::SystemTime;

use effect_rt::{Context as RawContext, FiberId, references as keys};

use crate::cause::Cause;
use crate::context::Reference;
use crate::observability::level::LogLevel;
use crate::references::{CurrentLogAnnotations, CurrentLogSpans};

/// What a logging effect logs: text and, optionally, a [`Cause`] it reports.
///
/// Every logging effect, such as [`Effect::log`](crate::Effect::log), accepts anything that
/// converts into a message: text (`&str` or `String`), a cause or a reference to one, which logs
/// the cause with empty text, or text with a cause built with [`LogMessage::with_cause`]. Causes
/// are rendered with [`Cause::pretty`], without its final newline, when the message is built.
///
/// ```
/// use effect_std::{Cause, LogMessage};
///
/// let text = LogMessage::from("cart loaded");
/// let reported = LogMessage::new("cart failed to load").with_cause(&Cause::fail("timeout"));
/// assert_ne!(text, reported);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogMessage {
    text: Arc<str>,
    cause: Option<Arc<str>>,
}

impl LogMessage {
    /// A message with `text` and no cause.
    #[must_use]
    pub fn new(text: impl Into<Arc<str>>) -> Self {
        Self { text: text.into(), cause: None }
    }

    /// The message reporting `cause`, replacing any cause it reported; an empty cause reports
    /// nothing.
    #[must_use]
    pub fn with_cause<E: fmt::Debug>(self, cause: &Cause<E>) -> Self {
        let rendered = (!cause.is_empty()).then(|| Arc::from(cause.pretty().trim_end()));
        Self { cause: rendered, ..self }
    }
}

impl From<&str> for LogMessage {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for LogMessage {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl<E: fmt::Debug> From<&Cause<E>> for LogMessage {
    fn from(cause: &Cause<E>) -> Self {
        Self::new("").with_cause(cause)
    }
}

impl<E: fmt::Debug> From<Cause<E>> for LogMessage {
    fn from(cause: Cause<E>) -> Self {
        Self::from(&cause)
    }
}

/// A log span: a label and when the effect it wraps started, on the fiber's clock.
///
/// [`Effectful::with_log_span`](crate::Effectful::with_log_span) records one in
/// [`CurrentLogSpans`](crate::references::CurrentLogSpans); every entry logged inside carries it,
/// and log lines show how long it has been running.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LogSpan {
    label: Arc<str>,
    start: SystemTime,
}

impl LogSpan {
    /// The span `label`, started at `start`.
    #[must_use]
    pub fn new(label: impl Into<Arc<str>>, start: SystemTime) -> Self {
        Self { label: label.into(), start }
    }

    /// The span's label.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// When the span started.
    #[must_use]
    pub fn start(&self) -> SystemTime {
        self.start
    }
}

/// One entry a [`Logger`](crate::Logger) receives.
///
/// An entry carries the level and message it was logged with, the fiber that logged it, the time
/// on that fiber's clock, and the fiber's log annotations and spans
/// ([`CurrentLogAnnotations`](crate::references::CurrentLogAnnotations) and
/// [`CurrentLogSpans`](crate::references::CurrentLogSpans)) at that moment.
///
/// Its `Display` form is the line the default [`StderrLogger`](crate::StderrLogger) writes: one
/// [logfmt](https://brandur.org/logfmt) line of `timestamp` (RFC 3339, UTC, milliseconds),
/// `level`, `fiber`, `message` (omitted when empty), `cause` (when present), each log span as
/// `label=<elapsed>ms` (innermost first), and each annotation as `key=value` (sorted by key).
/// Values with spaces, `=`, `"`, or control characters are quoted and escaped, and labels and
/// keys have those characters replaced by `_`, so an entry is always exactly one line:
///
/// ```text
/// timestamp=2026-11-30T19:59:39.428Z level=INFO fiber=#7 message="cart loaded" checkout=12ms request=42
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    level: LogLevel,
    message: Arc<str>,
    cause: Option<Arc<str>>,
    annotations: Arc<BTreeMap<String, String>>,
    spans: Arc<Vec<LogSpan>>,
    fiber_id: FiberId,
    timestamp: SystemTime,
}

impl LogEntry {
    /// The entry the fiber `fiber_id` logs with `context` as its current context.
    pub(crate) fn capture(
        level: LogLevel,
        message: &LogMessage,
        fiber_id: FiberId,
        context: &RawContext,
    ) -> Self {
        Self {
            level,
            message: Arc::clone(&message.text),
            cause: message.cause.clone(),
            annotations: context
                .get_as(CurrentLogAnnotations::ID)
                .unwrap_or_else(|| Arc::clone(&NO_ANNOTATIONS)),
            spans: context.get_as(CurrentLogSpans::ID).unwrap_or_else(|| Arc::clone(&NO_SPANS)),
            fiber_id,
            timestamp: keys::clock(context).now(),
        }
    }

    /// The level the entry was logged at.
    #[must_use]
    pub fn level(&self) -> LogLevel {
        self.level
    }

    /// The message text; empty when only a cause was logged.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The cause the entry reports, rendered with [`Cause::pretty`].
    #[must_use]
    pub fn cause(&self) -> Option<&str> {
        self.cause.as_deref()
    }

    /// The fiber's log annotations when it logged the entry.
    #[must_use]
    pub fn annotations(&self) -> &BTreeMap<String, String> {
        &self.annotations
    }

    /// The fiber's log spans when it logged the entry, innermost first.
    #[must_use]
    pub fn spans(&self) -> &[LogSpan] {
        &self.spans
    }

    /// The fiber that logged the entry.
    #[must_use]
    pub fn fiber_id(&self) -> FiberId {
        self.fiber_id
    }

    /// When the entry was logged, on the logging fiber's clock.
    #[must_use]
    pub fn timestamp(&self) -> SystemTime {
        self.timestamp
    }
}

static NO_ANNOTATIONS: LazyLock<Arc<BTreeMap<String, String>>> = LazyLock::new(Arc::default);
static NO_SPANS: LazyLock<Arc<Vec<LogSpan>>> = LazyLock::new(Arc::default);
