use std::sync::Arc;

use effect_rt::Effect as RawEffect;

use crate::context::{Reference, reference_value};
use crate::effect::Effect;
use crate::observability::entry::{LogEntry, LogMessage};
use crate::observability::level::LogLevel;
use crate::observability::logger::{Logger, StderrLogger};
use crate::references::{self, MinimumLogLevel};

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
    pub fn log(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Info, message.into())
    }

    /// Logs `message` at [`LogLevel::Trace`].
    pub fn log_trace(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Trace, message.into())
    }

    /// Logs `message` at [`LogLevel::Debug`], like [`Effect::log`].
    pub fn log_debug(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Debug, message.into())
    }

    /// Logs `message` at [`LogLevel::Info`], like [`Effect::log`].
    pub fn log_info(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Info, message.into())
    }

    /// Logs `message` at [`LogLevel::Warning`], like [`Effect::log`].
    pub fn log_warning(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Warning, message.into())
    }

    /// Logs `message` at [`LogLevel::Error`], like [`Effect::log`].
    pub fn log_error(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Error, message.into())
    }

    /// Logs `message` at [`LogLevel::Fatal`], like [`Effect::log`].
    pub fn log_fatal(message: impl Into<LogMessage>) -> Self {
        log_at(LogLevel::Fatal, message.into())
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
