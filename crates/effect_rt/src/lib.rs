//! Low-level, type-erased fiber runtime engine for `core-effect-rs`.
//!
//! `effect_rt` owns Effect 4's execution semantics once, for every typed crate built on it:
//!
//! - **Lazy effects.** A [`RawEffect`] describes a computation; running it on a fiber interprets
//!   it. Pure steps run in an iterative trampoline that neither suspends the Tokio task nor grows
//!   the call stack; asynchronous operations suspend once and resume the trampoline.
//! - **Fibers on Tokio tasks.** Each [`RawFiber`] runs on its own task. Children forked with
//!   [`RawEffect::fork`] are supervised: a finishing parent interrupts them and waits for them.
//!   The running fiber is available to Rust code through a Tokio task-local
//!   ([`current_fiber_id`]).
//! - **Cooperative interruption.** Interruption never aborts a task. A fiber observes it at its
//!   next interruptible point, skips failure handlers, and runs every finalizer in scope; inside
//!   [`RawEffect::uninterruptible`] regions it waits, so asynchronous cleanup completes.
//! - **Flattened causes.** Failures are a flat list of [`RawReason`]s: typed failures, defects,
//!   and interruptions.
//! - **Scopes, contexts, and generators.** [`RawScope`] runs finalizers in reverse order;
//!   [`RawContext`] is the persistent service and reference map a fiber inherits; generators
//!   ([`RawEffect::generator`]) drive a Rust future synchronously, running each effect it yields.
//! - **Concurrency primitives.** [`RawDeferred`], [`RawLatch`], [`RawSemaphore`],
//!   [`RawPartitionedSemaphore`], [`RawQueue`], and [`RawPubSub`] own every wait and hand-over:
//!   waits are interruptible, and interruption never loses an item or a permit.
//!
//! Applications use the typed `effect_std` crate, or the `core_effect` facade, rather than this
//! crate directly.
//!
//! ```
//! use effect_rt::{RawContext, RawEffect, RawExit, RawValue};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
//! let effect = RawEffect::from_fn(|| RawExit::Success(RawValue::owned("hello")))
//!     .ensuring(RawEffect::from_fn(RawExit::unit));
//! let exit = effect_rt::run(effect, RawContext::empty()).await;
//! assert!(matches!(exit, RawExit::Success(value) if value.downcast_ref::<&str>() == Some(&"hello")));
//! # });
//! ```

#![forbid(unsafe_code)]

mod cause;
mod clock;
mod concurrency;
mod context;
mod defect;
mod effect;
mod exit;
mod fiber;
mod fiber_id;
mod fiber_registry;
mod fork;
mod generator;
mod layer;
mod primitives;
mod random;
pub mod references;
mod run_loop;
mod runtime;
mod scheduler;
mod scope;
mod sync;
mod value;

pub use cause::{RawCause, RawCauseAnnotations, RawFailure, RawReason};
pub use clock::{Clock, LiveClock};
pub use concurrency::Concurrency;
pub use context::RawContext;
pub use defect::{AsyncInRunSyncDefect, Defect, RawAwaitInsideEffectGenDefect, TypeMismatchDefect};
pub use effect::{AsyncStart, RawEffect, Restore};
pub use exit::RawExit;
pub use fiber::{CurrentFiber, RawFiber, current_fiber_id};
pub use fiber_id::FiberId;
pub use fiber_registry::{FailureCopier, RawFiberRegistry, RegistryRunOptions};
pub use fork::{ForkInterruptibility, ForkOptions};
pub use generator::{GenSlot, GenYield};
pub use layer::{LayerId, MemoMap, RawLayer};
pub use primitives::{
    QueueStrategy, RawDeferred, RawLatch, RawPartitionedSemaphore, RawPubSub, RawQueue,
    RawSemaphore, RawSubscription,
};
pub use random::{LiveRandom, Random, SeededRandom};
pub use runtime::{RunFuture, run, run_fork, run_sync};
pub use scheduler::{Scheduler, TokioScheduler};
pub use scope::{ExecutionStrategy, FinalizerKey, RawScope};
pub use sync::BoxFuture;
pub use value::RawValue;
