//! The facade crate for `core-effect-rs`: Effect 4 for Tokio-first Rust behind one dependency.
//!
//! `core_effect` adds no behavior of its own; it re-exports the independently versioned
//! `effect_*` crates so applications track one version:
//!
//! - the crate root and [`std`] re-export [`effect_std`], the safe, strongly typed Effect API;
//! - [`rt`] re-exports [`effect_rt`], the low-level type-erased runtime;
//! - [`macros`] re-exports [`effect_macros`], the authoring and requirement macros;
//! - with the `testing` feature, `testing` re-exports `effect_testing`, the deterministic test
//!   utilities. Enable it only in `[dev-dependencies]` so test utilities never enter production
//!   binaries.
//!
//! Libraries that want a minimal dependency graph can depend on `effect_std` or `effect_rt`
//! directly instead.

#![forbid(unsafe_code)]

#[doc(no_inline)]
pub use effect_std::*;

#[doc(inline)]
pub use effect_macros as macros;
#[doc(inline)]
pub use effect_rt as rt;
#[doc(inline)]
pub use effect_std as std;
#[cfg(feature = "testing")]
#[doc(inline)]
pub use effect_testing as testing;

/// The types, traits, and macros most effect code uses: `use core_effect::prelude::*;`.
pub mod prelude {
    #[doc(no_inline)]
    pub use effect_std::prelude::*;
}
