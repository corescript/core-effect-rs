use std::fmt;

/// How severe a log entry is, ordered from least to most severe.
///
/// [`LogLevel::All`] and [`LogLevel::None`] bound the order for
/// [`MinimumLogLevel`](crate::references::MinimumLogLevel): `All` lets every entry through and
/// `None` drops every entry. No logging effect logs at either. The default level is
/// [`LogLevel::Info`], the level [`Effect::log`](crate::Effect::log) logs at.
///
/// ```
/// use effect_std::LogLevel;
///
/// assert!(LogLevel::Error > LogLevel::Warning);
/// assert!(LogLevel::All < LogLevel::Trace && LogLevel::Fatal < LogLevel::None);
/// assert_eq!(LogLevel::Warning.to_string(), "WARN");
/// assert_eq!(LogLevel::default(), LogLevel::Info);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    /// Below every level; as the minimum, nothing is dropped.
    All,
    /// The fine-grained steps of a computation.
    Trace,
    /// Diagnostic detail for developers.
    Debug,
    /// Normal operation worth recording; [`Effect::log`](crate::Effect::log) logs at this level.
    #[default]
    Info,
    /// Something unexpected the program handled.
    Warning,
    /// A failure of the operation being logged.
    Error,
    /// A failure the program cannot recover from.
    Fatal,
    /// Above every level; as the minimum, everything is dropped.
    None,
}

impl LogLevel {
    const fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Error => "ERROR",
            Self::Fatal => "FATAL",
            Self::None => "NONE",
        }
    }
}

/// The upper-case label log lines show: `ALL`, `TRACE`, `DEBUG`, `INFO`, `WARN`, `ERROR`,
/// `FATAL`, or `NONE`.
impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}
