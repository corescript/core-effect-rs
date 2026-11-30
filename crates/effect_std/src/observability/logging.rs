use std::fmt;
use std::iter;
use std::sync::Arc;

use effect_rt::{RawEffect, references as keys};

use crate::context::{Reference, reference_value};
use crate::effect::Effect;
use crate::observability::entry::{LogEntry, LogMessage, LogSpan};
use crate::observability::level::LogLevel;
use crate::observability::logger::{Logger, StderrLogger};
use crate::references::{self, CurrentLogAnnotations, CurrentLogSpans, MinimumLogLevel};

/// Logging effects never fail and need no service, so they are generic over the failure type and
/// environment and fit into any effect or generator.
impl<E, R> Effect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Logs `message` at [`LogLevel::Info`].
    ///
    /// The fiber's [`Logger`](crate::Logger) receives a [`LogEntry`](crate::LogEntry) with the
    /// message, the fiber's id, the time on its clock, and its current log annotations and spans,
    /// unless the level is below [`MinimumLogLevel`](crate::references::MinimumLogLevel); then
    /// the logger is not called. See [`Logger`](crate::Logger) for an example.
    #[must_use]
    pub fn log(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Info, message.into())
    }

    /// Logs `message` at [`LogLevel::Debug`], like [`Effect::log`].
    #[must_use]
    pub fn log_debug(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Debug, message.into())
    }

    /// Logs `message` at [`LogLevel::Info`], like [`Effect::log`].
    #[must_use]
    pub fn log_info(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Info, message.into())
    }

    /// Logs `message` at [`LogLevel::Warning`], like [`Effect::log`].
    #[must_use]
    pub fn log_warning(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Warning, message.into())
    }

    /// Logs `message` at [`LogLevel::Error`], like [`Effect::log`].
    #[must_use]
    pub fn log_error(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Error, message.into())
    }

    /// Logs `message` at [`LogLevel::Fatal`], like [`Effect::log`].
    #[must_use]
    pub fn log_fatal(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Fatal, message.into())
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs `self` with the log annotation `key` set to `value`, replacing any annotation with
    /// the same key, in [`CurrentLogAnnotations`](crate::references::CurrentLogAnnotations).
    ///
    /// Every entry logged inside carries the annotation, including entries from fibers forked
    /// inside; it ends when `self` does.
    ///
    /// ```
    /// use effect_std::Effect;
    ///
    /// let logged: Effect<()> = Effect::log("cart loaded").annotate_logs("request", 42);
    /// ```
    #[must_use]
    pub fn annotate_logs(self, key: impl Into<String>, value: impl fmt::Display) -> Self {
        let (key, value) = (key.into(), value.to_string());
        Self::from_raw_unchecked(self.into_raw().locally(move |context| {
            let mut annotations = reference_value::<CurrentLogAnnotations>(context);
            annotations.insert(key.clone(), value.clone());
            context.insert(CurrentLogAnnotations::ID, Arc::new(annotations))
        }))
    }

    /// Runs `self` inside the log span `label`, started now on the fiber's clock and added to
    /// [`CurrentLogSpans`](crate::references::CurrentLogSpans).
    ///
    /// Every entry logged inside carries the span, including entries from fibers forked inside;
    /// it ends when `self` does.
    #[must_use]
    pub fn with_log_span(self, label: impl Into<Arc<str>>) -> Self {
        let label = label.into();
        Self::from_raw_unchecked(self.into_raw().locally(move |context| {
            let started = LogSpan::new(Arc::clone(&label), keys::clock(context).now());
            let enclosing = context.get_as::<Vec<LogSpan>>(CurrentLogSpans::ID);
            let enclosing = enclosing.as_deref().map_or(&[][..], Vec::as_slice);
            let spans: Vec<LogSpan> =
                iter::once(started).chain(enclosing.iter().cloned()).collect();
            context.insert(CurrentLogSpans::ID, Arc::new(spans))
        }))
    }
}

fn log_at<E, R>(level: LogLevel, message: LogMessage) -> Effect<(), E, R> {
    Effect::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
        let context = fiber.context();
        if level >= reference_value::<MinimumLogLevel>(&context) {
            let entry = LogEntry::capture(level, &message, fiber.id(), &context);
            match context.get_as::<Arc<dyn Logger>>(references::Logger::ID) {
                Some(logger) => logger.log(&entry),
                None => StderrLogger.log(&entry),
            }
        }
        RawEffect::unit()
    }))
}
