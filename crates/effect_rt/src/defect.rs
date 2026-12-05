use std::any::Any;
use std::error::Error;
use std::fmt;
use std::panic::Location;
use std::sync::Arc;

/// An unexpected failure: a panic, a type mismatch at the raw boundary, or an explicit `die`.
///
/// A defect is not part of an effect's typed failure channel. It carries a message, an optional
/// payload a caller can inspect with [`Defect::payload`], and the source location that created
/// it when one is known.
///
/// ```
/// use effect_rt::{Defect, TypeMismatchDefect};
///
/// let defect = Defect::with_payload(TypeMismatchDefect::new("u32", "String"));
/// assert_eq!(defect.payload::<TypeMismatchDefect>().map(|m| m.expected()), Some("u32"));
/// assert!(defect.location().is_some());
/// ```
#[derive(Clone)]
pub struct Defect {
    message: Arc<str>,
    payload: Option<Arc<dyn Any + Send + Sync>>,
    location: Option<&'static Location<'static>>,
}

impl Defect {
    /// A defect described by `message`, located at the caller.
    #[track_caller]
    #[must_use]
    pub fn new(message: impl Into<Arc<str>>) -> Self {
        Self { message: message.into(), payload: None, location: Some(Location::caller()) }
    }

    /// A defect carrying `payload`, described by its `Display` output and located at the caller.
    #[track_caller]
    #[must_use]
    pub fn with_payload<P>(payload: P) -> Self
    where
        P: fmt::Display + Any + Send + Sync,
    {
        Self {
            message: payload.to_string().into(),
            payload: Some(Arc::new(payload)),
            location: Some(Location::caller()),
        }
    }

    /// The defect carrying `payload` as well, keeping its message and location.
    #[must_use]
    pub fn and_payload<P: Any + Send + Sync>(mut self, payload: P) -> Self {
        self.payload = Some(Arc::new(payload));
        self
    }

    /// The defect a caught panic becomes: its `&str` or `String` message, or a generic one.
    #[must_use]
    pub fn from_panic(panic: &(dyn Any + Send)) -> Self {
        let message: Arc<str> = if let Some(text) = panic.downcast_ref::<&str>() {
            (*text).into()
        } else if let Some(text) = panic.downcast_ref::<String>() {
            text.as_str().into()
        } else {
            "a panic with a non-string payload".into()
        };
        Self { message, payload: None, location: None }
    }

    /// The defect's description.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The payload, if it is a `P`.
    #[must_use]
    pub fn payload<P: Any>(&self) -> Option<&P> {
        self.payload.as_deref().and_then(|payload| payload.downcast_ref::<P>())
    }

    /// Where the defect was created, when known.
    #[must_use]
    pub fn location(&self) -> Option<&'static Location<'static>> {
        self.location
    }
}

impl fmt::Debug for Defect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Defect");
        debug.field("message", &self.message);
        if let Some(location) = self.location {
            debug.field("location", &format_args!("{location}"));
        }
        debug.finish_non_exhaustive()
    }
}

impl fmt::Display for Defect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Defect {}

/// Payload of the defect raised when an erased value does not have the type a typed layer asserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeMismatchDefect {
    expected: &'static str,
    actual: &'static str,
}

impl TypeMismatchDefect {
    /// A mismatch between the asserted type `expected` and the value's type `actual`.
    #[must_use]
    pub const fn new(expected: &'static str, actual: &'static str) -> Self {
        Self { expected, actual }
    }

    /// The type the typed layer asserted.
    #[must_use]
    pub const fn expected(&self) -> &'static str {
        self.expected
    }

    /// The type of the value the effect actually produced.
    #[must_use]
    pub const fn actual(&self) -> &'static str {
        self.actual
    }
}

impl fmt::Display for TypeMismatchDefect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected a value of type `{}`, found `{}`", self.expected, self.actual)
    }
}

impl Error for TypeMismatchDefect {}

/// Payload of the defect raised when a generator awaits a future that is not an effect yield.
///
/// Inside a generator, every `.await` must be a yield of an effect; a plain future suspends the
/// generator with nothing for the runtime to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct RawAwaitInsideEffectGenDefect;

impl fmt::Display for RawAwaitInsideEffectGenDefect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a generator awaited a future that is not an effect yield")
    }
}

impl Error for RawAwaitInsideEffectGenDefect {}

/// Payload of the defect raised when a synchronous run reaches an asynchronous operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AsyncInRunSyncDefect;

impl fmt::Display for AsyncInRunSyncDefect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a synchronous run reached an asynchronous operation")
    }
}

impl Error for AsyncInRunSyncDefect {}

#[cfg(test)]
mod tests {
    use super::{Defect, TypeMismatchDefect};

    #[test]
    fn panic_messages_become_defect_messages() {
        let from_str = Defect::from_panic(&"boom");
        let from_string = Defect::from_panic(&String::from("bang"));
        let from_other = Defect::from_panic(&42_u8);

        assert_eq!(from_str.message(), "boom");
        assert_eq!(from_string.message(), "bang");
        assert_eq!(from_other.message(), "a panic with a non-string payload");
    }

    #[test]
    fn payloads_are_found_only_by_their_own_type() {
        let defect = Defect::with_payload(TypeMismatchDefect::new("u8", "i64"));

        assert_eq!(defect.message(), "expected a value of type `u8`, found `i64`");
        assert_eq!(
            defect.payload::<TypeMismatchDefect>().map(TypeMismatchDefect::actual),
            Some("i64")
        );
        assert!(defect.payload::<String>().is_none());
    }
}
