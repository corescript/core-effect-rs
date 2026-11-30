//! Safe, idiomatic, strongly typed Rust projection of Effect 4.
//!
//! `effect_std` is a zero-duplication typed layer over [`effect_rt`]. All public APIs in this
//! crate forbid `unsafe` code.

#![forbid(unsafe_code)]

/// Re-export of the underlying low-level runtime crate for boundary interop.
pub use effect_rt as runtime;
