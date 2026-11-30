use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use effect_rt::{Defect, FiberId, RawCauseAnnotations};

/// Annotations and span names a [`Cause`] carries.
pub type CauseAnnotations = RawCauseAnnotations;

/// One reason an effect failed, in Effect 4's flattened cause.
#[derive(Debug, Clone)]
pub enum Reason<E> {
    /// An expected, typed failure.
    Fail(E),
    /// An unexpected defect.
    Die(Defect),
    /// Interruption, by the fiber that requested it when one did.
    Interrupt {
        /// The interrupting fiber; `None` when the interruption came from outside any fiber.
        fiber_id: Option<FiberId>,
    },
}

/// Every reason an effect failed: typed failures, defects, and interruptions, as a flat list.
///
/// Typed recovery (`catch`, `catch_if`, `or_else`, `retry`) handles a cause whose reasons are
/// failures and interruptions; a cause with any defect bypasses it and needs
/// [`catch_defect`](crate::Effect::catch_defect) or [`catch_cause`](crate::Effect::catch_cause).
///
/// ```
/// use effect_std::{Cause, Defect};
///
/// let cause = Cause::fail("not found").combine(Cause::die(Defect::new("bug")));
/// assert!(cause.has_fails() && cause.has_dies());
/// assert_eq!(cause.find_error_option(), Some(&"not found"));
/// assert_eq!(cause.map_error(str::len).failures().collect::<Vec<_>>(), vec![&9]);
/// ```
#[derive(Debug, Clone)]
pub struct Cause<E> {
    reasons: Vec<Reason<E>>,
    annotations: CauseAnnotations,
}

impl<E> Cause<E> {
    /// A cause with no reasons.
    #[must_use]
    pub fn empty() -> Self {
        Self::from_reasons(Vec::new())
    }

    /// A typed failure.
    #[must_use]
    pub fn fail(error: E) -> Self {
        Self::from_reasons(vec![Reason::Fail(error)])
    }

    /// A defect.
    #[must_use]
    pub fn die(defect: Defect) -> Self {
        Self::from_reasons(vec![Reason::Die(defect)])
    }

    /// Interruption by `fiber_id`, or from outside any fiber when `None`.
    #[must_use]
    pub fn interrupt(fiber_id: Option<FiberId>) -> Self {
        Self::from_reasons(vec![Reason::Interrupt { fiber_id }])
    }

    /// A cause holding `reasons` in order.
    #[must_use]
    pub fn from_reasons(reasons: Vec<Reason<E>>) -> Self {
        Self { reasons, annotations: CauseAnnotations::default() }
    }

    pub(crate) fn from_parts(reasons: Vec<Reason<E>>, annotations: CauseAnnotations) -> Self {
        Self { reasons, annotations }
    }

    pub(crate) fn into_parts(self) -> (Vec<Reason<E>>, CauseAnnotations) {
        (self.reasons, self.annotations)
    }

    /// Every reason of `self`, then every reason of `other` that is not an interruption `self`
    /// already records.
    #[must_use]
    pub fn combine(mut self, other: Self) -> Self {
        for reason in other.reasons {
            let duplicate = matches!(reason, Reason::Interrupt { fiber_id }
                if self.interruptions().any(|known| known == fiber_id));
            if !duplicate {
                self.reasons.push(reason);
            }
        }
        self.annotations.merge(other.annotations);
        self
    }

    /// The cause with `value` annotated under `key`.
    #[must_use]
    pub fn annotate(mut self, key: &'static str, value: impl Into<Arc<str>>) -> Self {
        self.annotations.insert(key, value);
        self
    }

    /// The reasons in order.
    #[must_use]
    pub fn reasons(&self) -> &[Reason<E>] {
        &self.reasons
    }

    /// The reasons, by value.
    #[must_use]
    pub fn into_reasons(self) -> Vec<Reason<E>> {
        self.reasons
    }

    /// The annotations.
    #[must_use]
    pub fn annotations(&self) -> &CauseAnnotations {
        &self.annotations
    }

    /// Whether the cause has no reasons.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reasons.is_empty()
    }

    /// Whether any reason is a typed failure.
    #[must_use]
    pub fn has_fails(&self) -> bool {
        self.failures().next().is_some()
    }

    /// Whether any reason is a defect.
    #[must_use]
    pub fn has_dies(&self) -> bool {
        self.defects().next().is_some()
    }

    /// Whether any reason is an interruption.
    #[must_use]
    pub fn has_interrupts(&self) -> bool {
        self.interruptions().next().is_some()
    }

    /// Whether the cause has reasons and every one is an interruption.
    #[must_use]
    pub fn has_interrupts_only(&self) -> bool {
        !self.reasons.is_empty()
            && self.reasons.iter().all(|reason| matches!(reason, Reason::Interrupt { .. }))
    }

    /// The typed failures, in order.
    pub fn failures(&self) -> impl Iterator<Item = &E> {
        self.reasons.iter().filter_map(|reason| match reason {
            Reason::Fail(error) => Some(error),
            _ => None,
        })
    }

    /// The defects, in order.
    pub fn defects(&self) -> impl Iterator<Item = &Defect> {
        self.reasons.iter().filter_map(|reason| match reason {
            Reason::Die(defect) => Some(defect),
            _ => None,
        })
    }

    fn interruptions(&self) -> impl Iterator<Item = Option<FiberId>> + '_ {
        self.reasons.iter().filter_map(|reason| match reason {
            Reason::Interrupt { fiber_id } => Some(*fiber_id),
            _ => None,
        })
    }

    /// The fibers that interrupted, without duplicates.
    #[must_use]
    pub fn interruptors(&self) -> BTreeSet<FiberId> {
        self.interruptions().flatten().collect()
    }

    /// The first typed failure.
    ///
    /// # Errors
    ///
    /// Returns the cause itself when it holds no typed failure.
    pub fn find_error(&self) -> Result<&E, &Self> {
        self.failures().next().ok_or(self)
    }

    /// The first typed failure, if any.
    #[must_use]
    pub fn find_error_option(&self) -> Option<&E> {
        self.failures().next()
    }

    /// Moves the first typed failure out.
    ///
    /// # Errors
    ///
    /// Returns the cause itself when it holds no typed failure.
    pub fn into_error(self) -> Result<E, Self> {
        let Some(index) = self.reasons.iter().position(|reason| matches!(reason, Reason::Fail(_)))
        else {
            return Err(self);
        };
        let mut reasons = self.reasons;
        match reasons.swap_remove(index) {
            Reason::Fail(error) => Ok(error),
            _ => unreachable!("the reason at `index` is a failure"),
        }
    }

    /// The first defect.
    ///
    /// # Errors
    ///
    /// Returns the cause itself when it holds no defect.
    pub fn find_defect(&self) -> Result<&Defect, &Self> {
        self.defects().next().ok_or(self)
    }

    /// The first interruption: `Some(fiber_id)` when the cause was interrupted.
    #[must_use]
    pub fn find_interrupt(&self) -> Option<Option<FiberId>> {
        self.interruptions().next()
    }

    /// The cause with every typed failure transformed by `f`; defects and interruptions are kept.
    #[must_use]
    pub fn map_error<E2>(self, mut f: impl FnMut(E) -> E2) -> Cause<E2> {
        let reasons = self
            .reasons
            .into_iter()
            .map(|reason| match reason {
                Reason::Fail(error) => Reason::Fail(f(error)),
                Reason::Die(defect) => Reason::Die(defect),
                Reason::Interrupt { fiber_id } => Reason::Interrupt { fiber_id },
            })
            .collect();
        Cause { reasons, annotations: self.annotations }
    }

    /// Whether typed recovery handles this cause: it has a typed failure and no defect.
    pub(crate) fn is_recoverable(&self) -> bool {
        self.has_fails() && !self.has_dies()
    }
}

impl<E: fmt::Debug> Cause<E> {
    /// A multi-line report of every reason, with spans and annotations.
    #[must_use]
    pub fn pretty(&self) -> String {
        let mut report = String::new();
        for reason in &self.reasons {
            let line = match reason {
                Reason::Fail(error) => format!("Fail: {error:?}"),
                Reason::Die(defect) => match defect.location() {
                    Some(location) => format!("Die: {} (at {location})", defect.message()),
                    None => format!("Die: {}", defect.message()),
                },
                Reason::Interrupt { fiber_id: Some(fiber_id) } => {
                    format!("Interrupt: by fiber {fiber_id}")
                }
                Reason::Interrupt { fiber_id: None } => {
                    String::from("Interrupt: from outside any fiber")
                }
            };
            report.push_str(&line);
            report.push('\n');
        }
        for span in self.annotations.spans() {
            report.push_str("  in span ");
            report.push_str(span);
            report.push('\n');
        }
        for (key, value) in self.annotations.entries() {
            report.push_str(&format!("  {key} = {value}\n"));
        }
        report
    }
}

impl<E: fmt::Debug> fmt::Display for Cause<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut reasons = self.reasons.iter().peekable();
        if reasons.peek().is_none() {
            return f.write_str("empty cause");
        }
        while let Some(reason) = reasons.next() {
            match reason {
                Reason::Fail(error) => write!(f, "failed with {error:?}")?,
                Reason::Die(defect) => write!(f, "died: {defect}")?,
                Reason::Interrupt { fiber_id: Some(fiber_id) } => {
                    write!(f, "interrupted by fiber {fiber_id}")?
                }
                Reason::Interrupt { fiber_id: None } => f.write_str("interrupted")?,
            }
            if reasons.peek().is_some() {
                f.write_str("; ")?;
            }
        }
        Ok(())
    }
}

/// Graceful completion: the signal that ends a `Queue`, a `Schedule`, or a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Done<A = ()>(pub A);

#[cfg(test)]
mod tests {
    use effect_rt::{Defect, FiberId};

    use super::{Cause, Reason};

    #[test]
    fn into_error_moves_the_first_failure_out() {
        let cause = Cause::interrupt(None)
            .combine(Cause::fail(String::from("a")))
            .combine(Cause::fail(String::from("b")));
        assert_eq!(cause.into_error().ok().as_deref(), Some("a"));
        assert!(Cause::<String>::interrupt(None).into_error().is_err());
    }

    #[test]
    fn recoverable_causes_have_failures_and_no_defects() {
        assert!(Cause::fail(1).combine(Cause::interrupt(Some(FiberId::new(2)))).is_recoverable());
        assert!(!Cause::fail(1).combine(Cause::die(Defect::new("bug"))).is_recoverable());
        assert!(!Cause::<u8>::interrupt(None).is_recoverable());
    }

    #[test]
    fn display_lists_every_reason() {
        let cause = Cause::fail("missing").combine(Cause::interrupt(Some(FiberId::new(4))));
        assert_eq!(cause.to_string(), "failed with \"missing\"; interrupted by fiber #4");
        assert!(matches!(cause.reasons(), [Reason::Fail(_), Reason::Interrupt { .. }]));
    }
}
