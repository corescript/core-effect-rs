//! Logging, log annotations and spans, tracing, and scoped reference overrides.
//!
//! None of this is a runtime semantic: loggers, levels, annotations, spans, and the tracer are
//! references in the fiber's context, read by effects built from `effect_rt`'s `with_fiber` and
//! `locally`, so forked fibers inherit them and `locally` scopes them like any other reference.

mod entry;
mod format;
mod level;
mod locally;
mod logger;
mod logging;
mod tracer;

pub use entry::{LogEntry, LogMessage, LogSpan};
pub use level::LogLevel;
pub use logger::{Logger, StderrLogger};
pub(crate) use tracer::traced;
pub use tracer::{NoopTracer, TraceSpan, Tracer};
