//! Safe, idiomatic, strongly typed Rust projection of Effect 4.
//!
//! `effect_std` is a zero-duplication typed layer over [`effect_rt`]. All public APIs in this
//! crate forbid `unsafe` code.
//!
//! The initial set of Effect types is being designed in `proposals/0001-rust-effect-projection.md`.

#![forbid(unsafe_code)]

/// Re-export of the underlying low-level runtime crate for boundary interop.
pub use effect_rt as runtime;

/// Returns the version of the underlying [`effect_rt`] runtime crate.
///
/// ```
/// assert!(!effect_std::runtime_version().is_empty());
/// ```
#[must_use]
pub const fn runtime_version() -> &'static str {
    effect_rt::version()
}

#[cfg(test)]
mod tests {
    use super::runtime_version;

    #[test]
    fn runtime_version_matches_package() {
        assert_eq!(runtime_version(), env!("CARGO_PKG_VERSION"));
    }
}
