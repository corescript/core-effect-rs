use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic identifier assigned to every fiber.
///
/// Every fiber the runtime starts takes the next identifier, so identifiers order fibers by
/// creation. [`FiberId::new`] exists for diagnostics and tests that need to name a fiber.
///
/// ```
/// use effect_rt::FiberId;
///
/// let id = FiberId::new(7);
/// assert_eq!(id.as_u64(), 7);
/// assert_eq!(id.to_string(), "#7");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FiberId(u64);

impl FiberId {
    /// Names the fiber with identifier `id`.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The identifier's number.
    #[must_use]
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for FiberId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::FiberId;

    #[test]
    fn allocated_identifiers_increase() {
        let first = FiberId::next();
        let second = FiberId::next();
        assert!(second > first);
    }
}
