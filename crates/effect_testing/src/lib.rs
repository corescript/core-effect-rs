//! Deterministic testing utilities for [`effect_std`].
//!
//! `effect_testing` will provide `TestClock`, `TestExecutor`, `TestRandom`, `TestLogger`, and test
//! runner helpers once `proposals/0001-rust-effect-projection.md` is approved for implementation.

#![forbid(unsafe_code)]

/// Returns the version of the tested [`effect_std`] runtime.
///
/// ```
/// assert!(!effect_testing::tested_runtime_version().is_empty());
/// ```
#[must_use]
pub const fn tested_runtime_version() -> &'static str {
    effect_std::runtime_version()
}

#[cfg(test)]
mod tests {
    use super::tested_runtime_version;

    #[test]
    fn tested_runtime_version_matches_package() {
        assert_eq!(tested_runtime_version(), env!("CARGO_PKG_VERSION"));
    }
}
