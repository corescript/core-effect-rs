use crate::cause::{Cause, Failure};
use crate::defect::Defect;
use crate::fiber_id::FiberId;
use crate::value::Value;

/// How an effect ended: a success value or a failure cause.
#[derive(Debug)]
pub enum Exit {
    /// The effect succeeded with this value.
    Success(Value),
    /// The effect failed for these reasons.
    Failure(Cause),
}

impl Exit {
    /// Success with `value`.
    #[must_use]
    pub fn succeed(value: Value) -> Self {
        Self::Success(value)
    }

    /// Success with `()`.
    #[must_use]
    pub fn unit() -> Self {
        Self::Success(Value::unit())
    }

    /// A typed failure.
    #[must_use]
    pub fn fail(failure: Failure) -> Self {
        Self::Failure(Cause::fail(failure))
    }

    /// Failure with `cause`.
    #[must_use]
    pub fn fail_cause(cause: Cause) -> Self {
        Self::Failure(cause)
    }

    /// Failure with a defect.
    #[must_use]
    pub fn die(defect: Defect) -> Self {
        Self::Failure(Cause::die(defect))
    }

    /// Failure by interruption.
    #[must_use]
    pub fn interrupt(fiber_id: Option<FiberId>) -> Self {
        Self::Failure(Cause::interrupt(fiber_id))
    }

    /// Whether the effect succeeded.
    #[must_use]
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success(_))
    }

    /// Whether the effect failed.
    #[must_use]
    pub fn is_failure(&self) -> bool {
        matches!(self, Self::Failure(_))
    }

    /// The failure cause, if the effect failed.
    #[must_use]
    pub fn cause(&self) -> Option<&Cause> {
        match self {
            Self::Success(_) => None,
            Self::Failure(cause) => Some(cause),
        }
    }

    /// What happened without the values: success with `()`, or the cause with every typed
    /// failure replaced by `()`. Finalizers and pollers observe exits this way.
    #[must_use]
    pub fn erased(&self) -> Self {
        match self {
            Self::Success(_) => Self::unit(),
            Self::Failure(cause) => Self::Failure(cause.erase_failures()),
        }
    }
}

/// An exit without its values, which can be shared between threads and turned back into a
/// [`Exit`] for each observer.
#[derive(Debug, Clone)]
pub(crate) struct ErasedExit(Option<Cause>);

impl ErasedExit {
    pub(crate) fn of(exit: &Exit) -> Self {
        Self(exit.cause().map(Cause::erase_failures))
    }

    pub(crate) fn to_exit(&self) -> Exit {
        self.0.clone().map_or_else(Exit::unit, Exit::Failure)
    }
}
