//! Low-level, type-erased fiber runtime engine for `core-effect-rs`.
//!
//! `effect_rt` owns Effect 4's execution semantics once, for every typed crate built on it:
//!
//! - **Lazy effects.** An [`Effect`] describes a computation; running it on a fiber interprets
//!   it. Pure steps run in an iterative trampoline that neither suspends the Tokio task nor grows
//!   the call stack; asynchronous operations suspend once and resume the trampoline.
//! - **Fibers on a scheduler.** Each [`Fiber`] runs as a task of its context's [`Scheduler`]:
//!   Tokio's by default ([`TokioScheduler`]), or a [`FifoScheduler`] that runs fibers strictly in
//!   the order they become ready. Children forked with [`Effect::fork`] are supervised: a
//!   finishing parent interrupts them and waits for them. The running fiber is available to Rust
//!   code through a Tokio task-local ([`current_fiber_id`]).
//! - **Workers.** A [`Worker`] runs effects on its own thread and FIFO scheduler, isolated from
//!   the caller's runtime.
//! - **Cooperative interruption.** Interruption never aborts a task. A fiber observes it at its
//!   next interruptible point, skips failure handlers, and runs every finalizer in scope; inside
//!   [`Effect::uninterruptible`] regions it waits, so asynchronous cleanup completes.
//! - **Flattened causes.** Failures are a flat list of [`Reason`]s: typed failures, defects,
//!   and interruptions.
//! - **Scopes, contexts, and generators.** [`Scope`] runs finalizers in reverse order;
//!   [`Context`] is the persistent service and reference map a fiber inherits; generators
//!   ([`Effect::generator`]) drive a Rust future synchronously, running each effect it yields.
//! - **Concurrency primitives.** [`Deferred`], [`Latch`], [`Semaphore`],
//!   [`PartitionedSemaphore`], [`Queue`], and [`PubSub`] own every wait and hand-over: waits are
//!   interruptible, and interruption never loses an item or a permit.
//!
//! The typed `effect_std` crate, re-exported by the `core_effect` facade, wraps these types
//! under the same names; this crate is reached there as `core_effect::rt`. Applications use the
//! typed crates rather than this one directly.
//!
//! ```
//! use effect_rt::{Context, Effect, Exit, Value};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
//! let effect = Effect::from_fn(|| Exit::Success(Value::owned("hello")))
//!     .ensuring(Effect::from_fn(Exit::unit));
//! let exit = effect_rt::run(effect, Context::empty()).await;
//! assert!(matches!(exit, Exit::Success(value) if value.downcast_ref::<&str>() == Some(&"hello")));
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
mod worker;

pub use cause::{Cause, CauseAnnotations, Failure, Reason};
pub use clock::{Clock, LiveClock};
pub use concurrency::Concurrency;
pub use context::Context;
pub use defect::{AsyncInRunSyncDefect, Defect, RawAwaitInsideEffectGenDefect, TypeMismatchDefect};
pub use effect::{AsyncStart, Effect, Restore};
pub use exit::Exit;
pub use fiber::{CurrentFiber, Fiber, current_fiber_id};
pub use fiber_id::FiberId;
pub use fiber_registry::{FailureCopier, FiberRegistry, RegistryRunOptions, RunPolicy};
pub use fork::{ForkInterruptibility, ForkOptions};
pub use generator::{GenSlot, GenYield};
pub use layer::{Layer, LayerId, MemoMap};
pub use primitives::{
    Deferred, Latch, PartitionedSemaphore, PubSub, Queue, QueueStrategy, Semaphore, Subscription,
};
pub use random::{LiveRandom, Random, SeededRandom};
pub use runtime::{RunFuture, run, run_fork, run_sync};
pub use scheduler::{FifoDriver, FifoScheduler, NeverIdle, Scheduler, TokioScheduler, UntilIdle};
pub use scope::{ExecutionStrategy, FinalizerKey, Scope};
pub use sync::BoxFuture;
pub use value::Value;
pub use worker::{Worker, WorkerRunFuture};
