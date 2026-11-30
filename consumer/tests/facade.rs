//! `core_effect` re-exports the workspace crates; these paths are its contract.

use core_effect::rt::{RawContext, RawEffect, RawExit};

#[test]
fn the_runtime_is_reachable_through_the_facade() {
    let exit = core_effect::rt::run_sync(RawEffect::unit(), RawContext::empty());
    assert!(matches!(exit, RawExit::Success(_)));
}
