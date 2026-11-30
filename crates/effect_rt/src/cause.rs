use std::any::{Any, type_name};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use crate::defect::{Defect, TypeMismatchDefect};
use crate::fiber_id::FiberId;

/// An erased typed failure: the value an effect failed with, and the name of its type.
#[derive(Clone)]
pub struct RawFailure {
    value: Arc<dyn Any + Send + Sync>,
    type_name: &'static str,
}

impl RawFailure {
    /// Erases `error`.
    #[must_use]
    pub fn new<E: Any + Send + Sync>(error: E) -> Self {
        Self { value: Arc::new(error), type_name: type_name::<E>() }
    }

    /// The name of the failure's type.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// Borrows the failure as an `E`.
    #[must_use]
    pub fn downcast_ref<E: Any>(&self) -> Option<&E> {
        self.value.downcast_ref()
    }

    /// Moves the failure out as an `E`.
    ///
    /// # Errors
    ///
    /// Returns a [`TypeMismatchDefect`] defect when the failure is not an `E`, and a defect when a
    /// clone of this failure is still alive; use [`RawFailure::take_cloned`] for failures that are
    /// shared on purpose.
    pub fn take<E: Any + Send + Sync>(self) -> Result<E, Defect> {
        let actual = self.type_name;
        let value = self.value.downcast::<E>().map_err(|_| mismatch::<E>(actual))?;
        Arc::try_unwrap(value).map_err(|_| {
            Defect::new(format!(
                "a shared `{actual}` failure cannot be moved out while other owners hold it"
            ))
        })
    }

    /// Moves the failure out as an `E`, cloning it when a clone of this failure is still alive.
    ///
    /// # Errors
    ///
    /// Returns a [`TypeMismatchDefect`] defect when the failure is not an `E`.
    pub fn take_cloned<E: Any + Send + Sync + Clone>(self) -> Result<E, Defect> {
        let actual = self.type_name;
        let value = self.value.downcast::<E>().map_err(|_| mismatch::<E>(actual))?;
        Ok(Arc::try_unwrap(value).unwrap_or_else(|shared| E::clone(&shared)))
    }
}

fn mismatch<E>(actual: &'static str) -> Defect {
    Defect::with_payload(TypeMismatchDefect::new(type_name::<E>(), actual))
}

impl fmt::Debug for RawFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawFailure").field("type", &self.type_name).finish_non_exhaustive()
    }
}

/// One reason an effect failed, in Effect 4's flattened cause.
#[derive(Debug, Clone)]
pub enum RawReason {
    /// An expected, typed failure.
    Fail(RawFailure),
    /// An unexpected defect.
    Die(Defect),
    /// Interruption, by the fiber that requested it when one did.
    Interrupt {
        /// The interrupting fiber; `None` when the interruption came from outside any fiber.
        fiber_id: Option<FiberId>,
    },
}

/// Key–value annotations and span names attached to a cause.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawCauseAnnotations {
    entries: Vec<(Cow<'static, str>, Arc<str>)>,
    spans: Vec<Arc<str>>,
}

impl RawCauseAnnotations {
    /// The value annotated under `key`, the latest one if several were.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.iter().rev().find(|(entry, _)| entry == key).map(|(_, value)| &**value)
    }

    /// Every annotation in the order it was added.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(key, value)| (&**key, &**value))
    }

    /// The spans the failure passed through, innermost first.
    pub fn spans(&self) -> impl Iterator<Item = &str> {
        self.spans.iter().map(|span| &**span)
    }

    /// Adds `value` under `key`.
    pub fn insert(&mut self, key: impl Into<Cow<'static, str>>, value: impl Into<Arc<str>>) {
        self.entries.push((key.into(), value.into()));
    }

    /// Records the span `name`, once.
    pub fn push_span(&mut self, name: impl Into<Arc<str>>) {
        let name = name.into();
        if !self.spans.contains(&name) {
            self.spans.push(name);
        }
    }

    /// Adds every annotation and span of `other`.
    pub fn merge(&mut self, other: Self) {
        self.entries.extend(other.entries);
        for span in other.spans {
            self.push_span(span);
        }
    }
}

/// Effect 4's flattened cause: every reason an effect failed, with its annotations.
///
/// ```
/// use effect_rt::{Defect, FiberId, RawCause, RawFailure};
///
/// let cause = RawCause::fail(RawFailure::new("not found"))
///     .combine(RawCause::interrupt(Some(FiberId::new(3))));
/// assert!(cause.has_fails() && cause.has_interrupts() && !cause.has_dies());
/// assert!(!cause.has_interrupts_only());
/// assert!(RawCause::die(Defect::new("bug")).has_dies());
/// ```
#[derive(Debug, Clone, Default)]
pub struct RawCause {
    reasons: Vec<RawReason>,
    annotations: RawCauseAnnotations,
}

impl RawCause {
    /// A cause with no reasons.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// A cause holding `reasons` in order.
    #[must_use]
    pub fn from_reasons(reasons: Vec<RawReason>) -> Self {
        Self { reasons, annotations: RawCauseAnnotations::default() }
    }

    /// A typed failure.
    #[must_use]
    pub fn fail(failure: RawFailure) -> Self {
        Self::from_reasons(vec![RawReason::Fail(failure)])
    }

    /// A defect.
    #[must_use]
    pub fn die(defect: Defect) -> Self {
        Self::from_reasons(vec![RawReason::Die(defect)])
    }

    /// Interruption by `fiber_id`, or from outside any fiber when `None`.
    #[must_use]
    pub fn interrupt(fiber_id: Option<FiberId>) -> Self {
        Self::from_reasons(vec![RawReason::Interrupt { fiber_id }])
    }

    /// Every reason of `self`, then every reason of `other` that is not an interruption `self`
    /// already records; annotations are merged.
    #[must_use]
    pub fn combine(mut self, other: Self) -> Self {
        for reason in other.reasons {
            let duplicate = matches!(reason, RawReason::Interrupt { fiber_id }
                if self.reasons.iter().any(|known| matches!(known, RawReason::Interrupt { fiber_id: id } if *id == fiber_id)));
            if !duplicate {
                self.reasons.push(reason);
            }
        }
        self.annotations.merge(other.annotations);
        self
    }

    /// The cause with `value` annotated under `key`.
    #[must_use]
    pub fn annotate(
        mut self,
        key: impl Into<Cow<'static, str>>,
        value: impl Into<Arc<str>>,
    ) -> Self {
        self.annotations.insert(key, value);
        self
    }

    /// The cause recording that it passed through the span `name`.
    #[must_use]
    pub fn with_span(mut self, name: impl Into<Arc<str>>) -> Self {
        self.annotations.push_span(name);
        self
    }

    /// The reasons in order.
    #[must_use]
    pub fn reasons(&self) -> &[RawReason] {
        &self.reasons
    }

    /// The cause's annotations.
    #[must_use]
    pub fn annotations(&self) -> &RawCauseAnnotations {
        &self.annotations
    }

    /// The reasons and annotations, by value.
    #[must_use]
    pub fn into_parts(self) -> (Vec<RawReason>, RawCauseAnnotations) {
        (self.reasons, self.annotations)
    }

    /// Reassembles a cause from [`RawCause::into_parts`].
    #[must_use]
    pub fn from_parts(reasons: Vec<RawReason>, annotations: RawCauseAnnotations) -> Self {
        Self { reasons, annotations }
    }

    /// Whether the cause has no reasons.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.reasons.is_empty()
    }

    /// Whether any reason is a typed failure.
    #[must_use]
    pub fn has_fails(&self) -> bool {
        self.reasons.iter().any(|reason| matches!(reason, RawReason::Fail(_)))
    }

    /// Whether any reason is a defect.
    #[must_use]
    pub fn has_dies(&self) -> bool {
        self.reasons.iter().any(|reason| matches!(reason, RawReason::Die(_)))
    }

    /// Whether any reason is an interruption.
    #[must_use]
    pub fn has_interrupts(&self) -> bool {
        self.reasons.iter().any(|reason| matches!(reason, RawReason::Interrupt { .. }))
    }

    /// Whether the cause has reasons and every one is an interruption.
    #[must_use]
    pub fn has_interrupts_only(&self) -> bool {
        !self.reasons.is_empty()
            && self.reasons.iter().all(|reason| matches!(reason, RawReason::Interrupt { .. }))
    }

    /// The fibers that interrupted, without duplicates.
    #[must_use]
    pub fn interruptors(&self) -> BTreeSet<FiberId> {
        self.reasons
            .iter()
            .filter_map(|reason| match reason {
                RawReason::Interrupt { fiber_id } => *fiber_id,
                _ => None,
            })
            .collect()
    }

    /// The cause with every typed failure replaced by `()`, so observers such as finalizers see
    /// what happened without sharing the failure values.
    #[must_use]
    pub fn erase_failures(&self) -> Self {
        self.map_failures(|_| RawFailure::new(()))
    }

    /// A copy of the cause with every typed failure replaced by what `f` makes of it, such as a
    /// deep copy that shares nothing with the original.
    #[must_use]
    pub fn map_failures(&self, f: impl Fn(&RawFailure) -> RawFailure) -> Self {
        let reasons = self
            .reasons
            .iter()
            .map(|reason| match reason {
                RawReason::Fail(failure) => RawReason::Fail(f(failure)),
                other => other.clone(),
            })
            .collect();
        Self { reasons, annotations: self.annotations.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::{RawCause, RawFailure, RawReason};
    use crate::defect::{Defect, TypeMismatchDefect};
    use crate::fiber_id::FiberId;

    #[test]
    fn combining_keeps_every_reason_but_repeated_interruptions() {
        let first =
            RawCause::interrupt(Some(FiberId::new(1))).combine(RawCause::die(Defect::new("bug")));
        let second = RawCause::interrupt(Some(FiberId::new(1))).combine(RawCause::interrupt(None));
        let combined = first.combine(second);

        assert_eq!(combined.reasons().len(), 3);
        assert_eq!(combined.interruptors().into_iter().collect::<Vec<_>>(), vec![FiberId::new(1)]);
    }

    #[test]
    fn interrupts_only_requires_at_least_one_reason() {
        assert!(!RawCause::empty().has_interrupts_only());
        assert!(RawCause::interrupt(None).has_interrupts_only());
    }

    #[test]
    fn failures_move_out_once_and_clone_when_shared() {
        let failure = RawFailure::new(String::from("missing"));
        let kept = failure.clone();

        assert!(failure.clone().take::<String>().is_err());
        assert_eq!(failure.take_cloned::<String>().ok().as_deref(), Some("missing"));
        assert_eq!(kept.take::<String>().ok().as_deref(), Some("missing"));
    }

    #[test]
    fn failures_of_another_type_are_mismatches() {
        let defect = RawFailure::new(4_u8).take::<String>().unwrap_err();
        assert!(defect.payload::<TypeMismatchDefect>().is_some());
    }

    #[test]
    fn erasing_failures_keeps_the_shape_of_the_cause() {
        let cause = RawCause::fail(RawFailure::new(9_u32)).combine(RawCause::interrupt(None));
        let erased = cause.erase_failures();

        assert!(
            matches!(erased.reasons(), [RawReason::Fail(unit), RawReason::Interrupt { fiber_id: None }]
            if unit.downcast_ref::<()>().is_some())
        );
    }

    #[test]
    fn annotations_and_spans_survive_combination() {
        let cause = RawCause::die(Defect::new("bug")).annotate("request", "42").with_span("load");
        let combined = cause.combine(RawCause::empty().with_span("load").with_span("handler"));

        assert_eq!(combined.annotations().get("request"), Some("42"));
        assert_eq!(combined.annotations().spans().collect::<Vec<_>>(), vec!["load", "handler"]);
    }
}
