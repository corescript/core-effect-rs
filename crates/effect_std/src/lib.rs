//! Safe, idiomatic, strongly typed Rust projection of [Effect](https://effect.website) 4.
//!
//! An [`Effect<A, E, R>`](Effect) describes a computation that succeeds with an `A`, fails with
//! an `E`, and requires the environment `R`; `rustc` checks all three. Effects are lazy and run
//! on fibers of the [`effect_rt`] runtime, which owns every execution semantic: interruption,
//! supervision, finalizers, and scheduling. This crate adds only types.
//!
//! Import [`prelude`] to use [`Effectful`], the shared combinator contract for [`Effect`],
//! [`ScopedEffect`], and application-defined effect types. Composing either scope kind with a
//! scoped computation preserves its scope requirement. Only an explicitly closed or provided
//! scope makes that computation runnable.
//!
//! ```
//! use std::sync::Arc;
//! use effect_std::prelude::*;
//!
//! struct Greeter {
//!     greeting: &'static str,
//! }
//! impl Service for Greeter {
//!     const ID: &'static str = "example/Greeter";
//! }
//!
//! fn greet<R: Has<Greeter>>(name: &'static str) -> Effect<String, std::convert::Infallible, R> {
//!     Effect::generator(move |y| async move {
//!         let greeter: Arc<Greeter> = y.service::<Greeter>().await;
//!         Ok(format!("{}, {name}", greeter.greeting))
//!     })
//! }
//!
//! # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
//! let program = greet("Ada").provide_service(Greeter { greeting: "Hello" });
//! assert_eq!(program.run().await.ok().as_deref(), Some("Hello, Ada"));
//! # });
//! ```
//!
//! Macros write the plumbing: [`effect!`] and [`#[effect_fn]`](effect_fn) build effects from
//! sequential code that runs effects with [`yield_!`], [`#[service]`](service) declares a service,
//! and [`#[layer]`](layer), [`merge_layers!`], [`provide_service!`], and
//! [`provide!`] combine and provide layers.
//!
//! ```
//! use effect_std::prelude::*;
//!
//! #[service("example/Greeter")]
//! struct Greeter {
//!     greeting: &'static str,
//! }
//!
//! #[effect_fn("greet", requires(Greeter))]
//! fn greet(name: &'static str) -> Effect<String, std::convert::Infallible, R> {
//!     let greeter = yield_!(Greeter);
//!     Ok(format!("{}, {name}", greeter.greeting))
//! }
//!
//! let program = greet("Ada").provide(Greeter::layer(Greeter { greeting: "Hello" }));
//! assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada"));
//! ```
//!
//! All public APIs in this crate forbid `unsafe` code.

#![forbid(unsafe_code)]

#[doc(hidden)]
pub mod __private;
mod cause;
mod context;
mod convert;
mod effect;
mod effectful;
mod exit;
mod fiber;
mod generator;
mod layer;
mod macros;
mod managed_runtime;
mod observability;
pub mod prelude;
mod primitives;
mod random;
pub mod references;
mod requirements;
mod schedule;
mod scope;
mod scope_kind;
mod scoped;
mod supervision;
mod worker;

pub use cause::{Cause, CauseAnnotations, Done, Reason};
pub use context::{Context, Reference};
pub use effect::{Effect, Restore, Resume, RunError, TimeoutError};
pub use effect_macros::{effect_fn, layer, service};
pub use effect_rt::MemoMap;
pub use effect_rt::{
    Concurrency, Defect, FiberId, ForkInterruptibility, ForkOptions, QueueStrategy,
    TypeMismatchDefect,
};
pub use effectful::Effectful;
pub use exit::Exit;
pub use fiber::{Fiber, InterruptHandle, SharedFiber};
pub use generator::{YieldEffect, Yielder};
pub use layer::Layer;
pub use managed_runtime::ManagedRuntime;
pub use observability::{
    LogEntry, LogLevel, LogMessage, LogSpan, Logger, NoopTracer, StderrLogger, TraceSpan, Tracer,
};
pub use primitives::{
    Deferred, Dequeue, Enqueue, Latch, PartitionedSemaphore, PubSub, Queue, QueueError, Ref,
    Semaphore, Subscription, SynchronizedRef,
};
pub use requirements::{Has, NoRequirements, Service, ServiceWitness, Single};
pub use schedule::{
    Cron, CronField, CronParseError, Schedule, ScheduleDecision, ScheduleDriver, ScheduleMetadata,
    ScheduleStep,
};
pub use scope::{CloseableScope, ExecutionStrategy, Scope};
pub use scope_kind::{CombineScope, ScopeKind, Scoped, Unscoped};
pub use scoped::{ScopedEffect, ScopedYielder};
pub use supervision::{FiberHandle, FiberMap, FiberSet, RunPolicy};
pub use worker::Worker;

/// The low-level runtime this crate projects, for interop with erased effects.
pub use effect_rt as runtime;
