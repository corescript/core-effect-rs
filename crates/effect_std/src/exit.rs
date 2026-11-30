use effect_rt::{Defect, FiberId};

use crate::cause::Cause;

/// How an effect ended: its value, or the cause of its failure.
///
/// ```
/// use effect_std::Exit;
///
/// let exit: Exit<u8, &str> = Exit::fail("missing");
/// assert!(exit.is_failure() && exit.has_fails());
/// assert_eq!(Exit::<u8, &str>::succeed(2).map(|n| n * 2).into_result().ok(), Some(4));
/// ```
#[derive(Debug, Clone)]
pub enum Exit<A, E> {
    /// The effect succeeded with this value.
    Success(A),
    /// The effect failed with this cause.
    Failure(Cause<E>),
}

impl<A, E> Exit<A, E> {
    /// Success with `value`.
    #[must_use]
    pub fn succeed(value: A) -> Self {
        Self::Success(value)
    }

    /// A typed failure.
    #[must_use]
    pub fn fail(error: E) -> Self {
        Self::Failure(Cause::fail(error))
    }

    /// Failure with `cause`.
    #[must_use]
    pub fn fail_cause(cause: Cause<E>) -> Self {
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

    /// Whether the effect failed with a typed failure.
    #[must_use]
    pub fn has_fails(&self) -> bool {
        self.cause().is_some_and(Cause::has_fails)
    }

    /// Whether the effect failed with a defect.
    #[must_use]
    pub fn has_dies(&self) -> bool {
        self.cause().is_some_and(Cause::has_dies)
    }

    /// Whether the effect was interrupted.
    #[must_use]
    pub fn has_interrupts(&self) -> bool {
        self.cause().is_some_and(Cause::has_interrupts)
    }

    /// The cause, if the effect failed.
    #[must_use]
    pub fn cause(&self) -> Option<&Cause<E>> {
        match self {
            Self::Success(_) => None,
            Self::Failure(cause) => Some(cause),
        }
    }

    /// The exit with its value transformed by `f`.
    #[must_use]
    pub fn map<B>(self, f: impl FnOnce(A) -> B) -> Exit<B, E> {
        match self {
            Self::Success(value) => Exit::Success(f(value)),
            Self::Failure(cause) => Exit::Failure(cause),
        }
    }

    /// The exit with its typed failures transformed by `f`.
    #[must_use]
    pub fn map_error<E2>(self, f: impl FnMut(E) -> E2) -> Exit<A, E2> {
        match self {
            Self::Success(value) => Exit::Success(value),
            Self::Failure(cause) => Exit::Failure(cause.map_error(f)),
        }
    }

    /// The value, or the cause of the failure.
    ///
    /// # Errors
    ///
    /// Returns the cause when the effect failed.
    pub fn into_result(self) -> Result<A, Cause<E>> {
        match self {
            Self::Success(value) => Ok(value),
            Self::Failure(cause) => Err(cause),
        }
    }

    /// Borrows the value or the cause.
    #[must_use]
    pub fn as_ref(&self) -> Exit<&A, &E> {
        match self {
            Self::Success(value) => Exit::Success(value),
            Self::Failure(cause) => {
                let reasons = cause
                    .reasons()
                    .iter()
                    .map(|reason| match reason {
                        crate::Reason::Fail(error) => crate::Reason::Fail(error),
                        crate::Reason::Die(defect) => crate::Reason::Die(defect.clone()),
                        crate::Reason::Interrupt { fiber_id } => {
                            crate::Reason::Interrupt { fiber_id: *fiber_id }
                        }
                    })
                    .collect();
                Exit::Failure(Cause::from_parts(reasons, cause.annotations().clone()))
            }
        }
    }
}
