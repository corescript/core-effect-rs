//! Low-level, type-erased fiber runtime engine for `core-effect-rs`.
//!
//! This crate owns the shared execution semantics—fiber lifecycle, interruption masks, scoped
//! finalizers, context inheritance, layer memoization, and Tokio-first scheduling—that higher-level
//! typed crates such as `effect_std` project safely.
//!
//! The initial set of runtime types is being designed in `proposals/0001-rust-effect-projection.md`.

#![forbid(unsafe_code)]

/// Crate version string reported by Cargo.
#[must_use]
pub const fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn reports_non_empty_version() {
        assert!(!version().is_empty());
    }
}
