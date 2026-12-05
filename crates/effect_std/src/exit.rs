use effect_rt::{Defect, FiberId};

use crate::cause::Cause;

/// How an effect ended: its value, or the cause of its failure.
///
/// An exit converts to and from a [`Result`]: a `Result<A, E>` becomes a success or a typed
/// failure, and an exit becomes `Ok` of its value or `Err` of its cause.
///
/// ```
/// use effect_std::{Cause, Exit};
///
/// let exit: Exit<u8, &str> = Exit::fail("missing");
/// assert!(exit.is_failure() && exit.has_failure() && !exit.has_interruption());
/// assert_eq!(Exit::<u8, &str>::succeed(2).map(|n| n * 2).into_result().ok(), Some(4));
///
/// let parsed: Exit<u8, String> = "7".parse::<u8>().map_err(|error| error.to_string()).into();
/// let result: Result<u8, Cause<String>> = parsed.into();
/// assert_eq!(result.ok(), Some(7));
/// ```
#[derive(Debug, Clone)]
#[must_use = "an exit reports how an effect ended, including its failure"]
pub enum Exit<A, E> {
    /// The effect succeeded with this value.
    Success(A),
    /// The effect failed with this cause.
    Failure(Cause<E>),
}

impl<A, E> Exit<A, E> {
    /// Success with `value`.
    pub fn succeed(value: A) -> Self {
        Self::Success(value)
    }

    /// A typed failure.
    pub fn fail(error: E) -> Self {
        Self::Failure(Cause::fail(error))
    }

    /// Failure with `cause`.
    pub fn fail_cause(cause: Cause<E>) -> Self {
        Self::Failure(cause)
    }

    /// Failure with a defect.
    pub fn die(defect: Defect) -> Self {
        Self::Failure(Cause::die(defect))
    }

    /// Failure by interruption.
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
    pub fn has_failure(&self) -> bool {
        self.cause().is_some_and(Cause::has_failure)
    }

    /// Whether the effect failed with a defect.
    #[must_use]
    pub fn has_defect(&self) -> bool {
        self.cause().is_some_and(Cause::has_defect)
    }

    /// Whether the effect was interrupted.
    #[must_use]
    pub fn has_interruption(&self) -> bool {
        self.cause().is_some_and(Cause::has_interruption)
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
    pub fn map<B>(self, f: impl FnOnce(A) -> B) -> Exit<B, E> {
        match self {
            Self::Success(value) => Exit::Success(f(value)),
            Self::Failure(cause) => Exit::Failure(cause),
        }
    }

    /// The exit with its typed failures transformed by `f`.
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

/// `Ok` of the value, or `Err` of the cause, like [`Exit::into_result`].
impl<A, E> From<Exit<A, E>> for Result<A, Cause<E>> {
    fn from(exit: Exit<A, E>) -> Self {
        exit.into_result()
    }
}

/// A success with the `Ok` value, or a typed failure with the `Err` error.
impl<A, E> From<Result<A, E>> for Exit<A, E> {
    fn from(result: Result<A, E>) -> Self {
        match result {
            Ok(value) => Self::Success(value),
            Err(error) => Self::fail(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use effect_rt::{Defect, FiberId};

    use super::Exit;
    use crate::cause::Cause;

    #[test]
    fn results_convert_into_exits_and_back() {
        let ok: Exit<u8, &str> = Ok(3).into();
        assert!(matches!(ok, Exit::Success(3)));

        let err: Exit<u8, &str> = Err("missing").into();
        assert_eq!(err.cause().and_then(Cause::first_error), Some(&"missing"));

        let back: Result<u8, Cause<&str>> = err.into();
        assert_eq!(back.err().as_ref().and_then(Cause::first_error), Some(&"missing"));
        assert_eq!(Result::<u8, Cause<&str>>::from(Exit::succeed(5)).ok(), Some(5));
    }

    #[test]
    fn predicates_report_the_reasons_of_a_failure() {
        let died = Exit::<u8, &str>::die(Defect::new("bug"));
        assert!(died.has_defect() && !died.has_failure() && !died.has_interruption());

        let interrupted = Exit::<u8, &str>::interrupt(Some(FiberId::new(1)));
        assert!(interrupted.has_interruption() && !interrupted.has_defect());

        let succeeded = Exit::<u8, &str>::succeed(1);
        assert!(
            !succeeded.has_failure() && !succeeded.has_defect() && !succeeded.has_interruption()
        );
    }
}
