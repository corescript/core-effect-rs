//! Deterministic testing for `effect_std`: virtual time, quiescence-aware scheduling, and
//! captured logs.
//!
//! [`run_effect_test`] runs an effect on a single-threaded test runtime. Its fibers take turns
//! strictly in the order they become ready on a [`TestExecutor`], which knows when every fiber
//! has finished or parked; time comes from a [`TestClock`], which moves only when the test moves
//! it; random draws come from a seeded [`TestRandom`]; and log entries go to a [`TestLogger`].
//! Each also has a layer that installs it under any runtime.
//!
//! ```
//! use std::convert::Infallible;
//! use std::time::Duration;
//!
//! use effect_std::{Effect, Effectful};
//! use effect_testing::{TestClock, run_effect_test};
//!
//! let program = Effect::<(), Infallible>::sleep(Duration::from_secs(3600))
//!     .as_value("woke")
//!     .fork_child::<Infallible>()
//!     .flat_map(|fiber| TestClock::advance(Duration::from_secs(3600)).zip_right(fiber.join()));
//!
//! // An hour of virtual time passes at once.
//! assert_eq!(run_effect_test(program), "woke");
//! ```

#![forbid(unsafe_code)]

mod clock;
mod executor;
mod logger;
mod random;
mod run;

pub use clock::TestClock;
pub use effect_macros::effect_test;
pub use executor::TestExecutor;
pub use logger::TestLogger;
pub use random::TestRandom;
pub use run::{run_effect_test, run_effect_test_exit};
