---
id: proposal.0004
title: Rust API Alignment with CoreScript Swift Projection
authors: [Mark Malstrom]
status: awaiting-implementation
pull-request: https://github.com/corescript/core-effect-rs/pull/4
issues: []
supersedes: []
---

# Rust API Alignment with CoreScript Swift Projection

## Summary

Bring the API design refinements established in CoreScript's Swift projection (`CS-0001`, `corescript/evolution` PR #5) to `core-effect-rs` in an idiomatic Rust 2024 form across all five workspace crates (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, and `core_effect`): eliminate `*_unsafe` names in `#![forbid(unsafe_code)]` crates and align the surface with the Rust API Guidelines; derive `<module_path>::<Name>` identifiers automatically for bare `#[effect_fn]` and `#[service]`; rename `#[environment]` to `#[layer]`; extend `#[service]` to support Rust traits via `Arc<dyn Trait>`; introduce a `ScopeKind`-parameterized `Effectful` trait sharing combinators across `Effect`, `ScopedEffect`, and custom user effect types; strip `Raw*` prefixes inside `effect_rt`; add `FifoScheduler` and `Worker` as Tokio counterparts to Swift's `FIFOExecutor` and `actor Worker`; and adopt a checked-in runnable example program (`examples/cart_demo.rs`) as the end-of-implementation Workbench preview gate.

## Motivation

Proposal 0001 ([`0001-rust-effect-projection.md`](./0001-rust-effect-projection.md)) delivered a working, zero-`unsafe`, Tokio-first Effect 4.1.7 workspace. During subsequent design review of the companion Swift projection (`CS-0001` in `corescript/evolution` PR #5), seven high-leverage API and runtime refinements emerged that directly address rough edges in `core-effect-rs` today—and doing them before `0.1.0` publication avoids locking early TypeScript-isms and ergonomic friction into a published semver contract:

1. **`*_unsafe` names violate Rust's strongest keyword convention.** Every crate in this workspace—including `effect_rt`—currently carries `#![forbid(unsafe_code)]`, yet exposes **12** `*_unsafe` methods in `effect_std` (`Ref::make_unsafe`, `Deferred::make_unsafe`, `Latch::make_unsafe`, `Semaphore::make_unsafe`, `Enqueue::offer_unsafe`, `Enqueue::fail_cause_unsafe`, `PubSub::publish_unsafe`, etc.) and **19** `*_unsafe` methods in `effect_rt`. In Rust, `unsafe` means memory unsafety; using it for memory-safe synchronous allocation or eager non-effectful operations misleads Rust developers and violates the [Rust API Guidelines](https://rust-lang.github.io/api-guidelines/).
2. **Boilerplate string identifiers and struct-only services create friction.** Writing `#[service("shop/CartStore")]` and `#[effect_fn("load_cart")]` forces redundant string literals that drift when items are renamed. Likewise, `#[service]` currently only supports `struct` and `enum`, forcing trait-like services into manual `Arc<dyn Fn(...)>` closure fields instead of idiomatic Rust traits (`pub trait CartStore: Send + Sync`) with concrete implementors (`SqliteCartStore`, `InMemoryCartStore`).
3. **Terminology drift with Effect 4 and `CS-0001`.** `#[environment]` invents a Rust-only macro name where Effect and `CS-0001` use `Layer` / `@Layer`.
4. **Severely incomplete `ScopedEffect` combinators.** Today `Effect<A, E, R>` exposes ~100 methods while `ScopedEffect<A, E, R>` manually duplicates only 6 (`into_raw`, `map`, `flat_map`, `zip_right`, `map_error`, `generator`), forcing awkward `ScopedEffect::from(...)` wrappers (visible in [`consumer/tests/supervision.rs`](../consumer/tests/supervision.rs)) and even causing a span-tracing discrepancy (`__private::scoped_with_span` bypasses `Tracer`).
5. **Noisy `Raw*` prefixes inside `effect_rt`.** `effect_rt` prefixes 19 core runtime types with `Raw*` (`RawEffect`, `RawCause`, `RawExit`, `RawFiber`, `RawScope`, `RawContext`, `RawLayer`, etc.) even though Rust already namespaces them under `effect_rt::*` and `core_effect::rt::*`.
6. **Non-deterministic runnable-fiber scheduling.** `TokioScheduler` and `effect_testing::TestExecutor` both delegate runnable task scheduling to Tokio's `current_thread` / multi-thread schedulers, whose LIFO slot optimization can reorder ready fibers relative to `core-effect-ts` and `core-effect-swift`'s strict FIFO job queues. Rust also lacks an isolated single-threaded actor-style `Worker` handle for deterministic FIFO workloads and shared `core-effect-conformance` turn-order parity.
7. **Missing end-to-end human ergonomics preview.** Per `corescript/evolution/policies/workbench-preview.md`, unit tests and `consumer/tests/` verify correctness, but a checked-in runnable example program written strictly against `core_effect` is the primary artifact for evaluating real consumer ergonomics.

## Domain grounding

### Established context

- **Companion Swift specification (`CS-0001`, `corescript/evolution` PR #5):** Establishes the cross-projection refinements adapted here: Swift API Guidelines alignment (eliminating `*Unsafe`), auto-derived `<Module>::<Name>` identifiers on bare `@EffectFn` and `@Service`, `@Layer` naming, protocol-based `@Service`, `Effectful` parameterized by `ScopeKind` (`Unscoped` / `Scoped`), unprefixed low-level runtime names (`CoreEffect::Effect` vs. `Effect::Effect`), `FIFOExecutor` + `actor Worker`, and the `Examples/CartDemo` Workbench preview gate.
- **Workbench Preview Policy (`corescript/evolution/policies/workbench-preview.md`):** Requires every library/runtime proposal to specify a checked-in, public-API-only runnable example program executable with a single native command (`cargo run --example <name>`).
- **Current workspace inventory (audited directly from `main`):**
  - `effect_rt`: 52 root exports + `pub mod references`, including 19 type-erased `Raw*` types (plus `RawAwaitInsideEffectGenDefect`, where `Raw` means raw `.await`, not type-erased) and 19 `*_unsafe` methods in `crates/effect_rt/src/primitives/`. Already `#![forbid(unsafe_code)]`.
  - `effect_std`: 12 `*_unsafe` methods across `Ref`, `SynchronizedRef`, `Deferred`, `Latch`, `Semaphore`, `PubSub`, and `Enqueue`; 4 keyword-dodging names (`yield_!`, `Deferred::await_`, `Latch::await_`, `Schedule::while_`); 6 duplicated combinators on `ScopedEffect` vs. ~100 methods on `Effect`; missing `#[must_use]` on lazy types (`Effect`, `ScopedEffect`, `Layer`, `Schedule`, `Exit`, `Fiber`) and on all `Enqueue`/`Dequeue` methods; an unconstrained-environment bug in `Effect::async_callback<C>`; and an unnecessary `E: Clone` bound on `Effect::timeout`.
  - `effect_macros`: `#[service("...")]` (requires string literal, `struct`/`enum` only), `#[effect_fn]` (omits span when bare), `#[environment]` (tuple/named structs of `ServiceWitness<S>` without `Clone`/`Copy`), `effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `merge_layers!`, `provide_service!`, `provide!`, `#[effect_test]`.
  - `effect_testing`: `TestExecutor` wraps Tokio `current_thread` via `Handle::spawn` + `TrackedWaker` for quiescence, without a dedicated FIFO ready queue; `TestClock`, `TestRandom`, `TestLogger`, `run_effect_test`, `run_effect_test_exit`.
- **In-flight sibling PRs on `corescript/core-effect-rs`:**
  - PR #2 (`stream/effect-stream`, `proposals/0002-effect-stream.md`): `effect_stream` (`Stream`, `Sink`, `Channel`, `Pull`, `Take`).
  - PR #3 (`schema/effect-schema`, `proposals/0003-effect-schema.md`): `effect_schema` (`Schema`, codecs, JSON Schema).
  - Neither is merged yet; this proposal takes number `0004` (`proposals/0004-rust-api-alignment.md`) and explicitly documents coordination with both.
- **Rust 2024 / Tokio constraints verified with `rustc 1.100.0`:**
  - `Service` without a `Sized` bound (`S: Service + ?Sized`) permits `impl Service for dyn CartStore` while keeping `ServiceWitness<dyn CartStore>` and `Single<dyn CartStore>` `Sized + Copy`.
  - Generic Associated Types (GATs) on a sealed `ScopeKind` trait plus a `CombineScope<Other>` trait express `Effectful` combinators once for `Effect`, `ScopedEffect`, and custom user effect types—automatically promoting mixed `Effect` + `ScopedEffect` chains to `ScopedEffect` without ever dropping a `Scope`.
  - Stable Tokio (`tokio = "1.38"`) does not expose `disable_lifo_slot()` (which remains `#[cfg(tokio_unstable)]`), so strict FIFO determinism on stable Tokio requires an explicit `VecDeque`-backed `FifoScheduler` using safe `std::task::Wake` driven inside a `LocalSet` on a `current_thread` Tokio runtime.

### Relevant constraints and principles

- [VISION.md](../VISION.md): _Project the semantics, write idiomatic Rust_; _Separate the engine from the surface_; _Make invalid programs uncompilable_; _Tokio-first, never Tokio-leaking_; _Narrow, composable `effect_*` crates_.
- [AGENTS.md](../AGENTS.md): `#![forbid(unsafe_code)]` on `effect_std`, `effect_macros`, `effect_testing`, and `core_effect` (and preserved on `effect_rt`); `consumer/tests/` updated in the same commit as public API changes; zero warnings under `mise run check` (`test`, `doc`, `package`, `consumer`, `publish:dry-run`, `hk check --all`, `validate`); Rust `1.100.0`, edition `2024`.
- [`.agents/skills/writing-rust/SKILL.md`](../.agents/skills/writing-rust/SKILL.md): no panicking constructors on fallible OS calls (e.g., thread spawning in `Worker::new`), concrete error types implementing `Display` + `std::error::Error` with `source()`, `#[must_use]` on pure/lazy values, and standard trait impls wherever semantics hold.

### Quality bar

- Every Rust 2024 type, trait, GAT, `?Sized` service, and safe `Wake` design in this proposal has been verified to compile cleanly with `rustc 1.100.0 --edition=2024` under `#![forbid(unsafe_code)]`.
- Zero regressions in Effect 4.1.7 behavioral semantics, `trybuild` compile-fail coverage, or cross-crate packaging (`mise run consumer` with and without `--features testing`).
- `FifoScheduler` and `Worker` must pass deterministic turn-order tests proving that Tokio's LIFO slot cannot reorder ready fibers.

### Remaining uncertainty

None.

## Existing baseline

All five crates (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, `core_effect`) are currently at pre-release `0.0.0` on `main` (nothing has been published to crates.io yet). `mise run check` passes on `main`, and [`consumer/tests/`](../consumer/tests/) exercises all five packaged `.crate` archives from outside.

## Proposed solution

After this proposal, idiomatic Rust code written against `core_effect` uses trait-based `#[service]` with auto-derived IDs, bare `#[effect_fn]` with auto-derived spans, `#[layer]` for composed environments, `Effectful` combinators shared across `Effect`, `ScopedEffect`, and custom effect types, `::new(...)` / `*_sync` / `wait()` instead of `*_unsafe` / `await_()`, and `Worker` for isolated deterministic FIFO execution:

```rust
use core_effect::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cart {
    pub id: String,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreError(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadCartError {
    Store(StoreError),
    NotFound { id: String },
}

// Trait-based service: auto-derives `ID = concat!(module_path!(), "::CartStore")`.
#[service]
pub trait CartStore: Send + Sync {
    fn find(&self, id: &str) -> Effect<Option<Cart>, StoreError>;
}

// Lightweight config/value struct service: explicit ID for cross-runtime parity.
#[service("shop/PricingConfig")]
#[derive(Debug, Clone)]
pub struct PricingConfig {
    pub currency: String,
}

// Composed environment declared with `#[layer]` (coexists with `Layer<Out, E, In>`).
#[layer]
pub struct AppLayer(dyn CartStore, PricingConfig);

// Bare `#[effect_fn]` auto-derives span `concat!(module_path!(), "::load_cart")`.
#[effect_fn(requires(dyn CartStore, PricingConfig))]
pub fn load_cart(id: String) -> Effect<Cart, LoadCartError, R> {
    let store = yield_!(dyn CartStore);
    let config = yield_!(PricingConfig);
    yield_!(Effect::log_info(format!("loading cart {id} ({})", config.currency)));
    let cart = yield_!(store.find(&id).map_error(LoadCartError::Store).widen());
    cart.ok_or(LoadCartError::NotFound { id })
}

// Concrete implementor constructs a layer directly without closure-field boilerplate.
struct InMemoryCartStore {
    carts: Ref<Vec<Cart>>, // synchronous allocation via `Ref::new(...)`
}

impl CartStore for InMemoryCartStore {
    fn find(&self, id: &str) -> Effect<Option<Cart>, StoreError> {
        let target = id.to_owned();
        self.carts.get().map(move |carts| carts.into_iter().find(|c| c.id == target))
    }
}

// Wiring and execution:
// let store = InMemoryCartStore { carts: Ref::new(vec![...]) };
// let app_layer = AppLayer::layer(store.into_layer(), PricingConfig { currency: "USD".into() }.into_layer());
// let runtime = ManagedRuntime::new(app_layer);
// let cart = runtime.run(load_cart("42".into())).await?;
//
// Isolated single-threaded deterministic FIFO execution:
// let worker = Worker::new("cart-worker")?;
// let exit = worker.run_exit(Effect::succeed(42)).await;
// worker.shutdown().await;
```

## Detailed design

### 1. Rust API Guidelines Pass & Elimination of `*_unsafe`

#### 1.1 Universal `::new(...)` vs. `::make(...)` & `*_sync` / `poll()` Convention

Across `effect_std` and `effect_rt`, every `*_unsafe` name is removed and replaced by a single, consistent Rust rule:

- **`Type::new(...) -> Self`** — memory-safe synchronous allocation (zero `unsafe`).
- **`Type::make(...) -> Effect<Self, ...>`** (or `ScopedEffect<Self, ...>`) — lazy effectful construction.
- **`op_sync(...)` / `poll()`** — eager, non-effectful operations executed synchronously outside an `Effect`.

##### `effect_std` `*_unsafe` & Synchronous Constructor Remapping (12 methods + missing constructors)

| Current (`effect_std`)                                 | Proposed (`effect_std`)                                                      | Notes                                                                        |
| ------------------------------------------------------ | ---------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| `Ref::make_unsafe(v)`                                  | `Ref::new(v)`                                                                | Synchronous constructor; `Ref::make(v)` stays effectful.                     |
| `SynchronizedRef::make_unsafe(v)`                      | `SynchronizedRef::new(v)`                                                    | Synchronous constructor; `SynchronizedRef::make(v)` stays effectful.         |
| `Deferred::make_unsafe()`                              | `Deferred::new()`                                                            | Also `impl Default for Deferred<A, E>`.                                      |
| `Deferred::done_unsafe(&self, exit)`                   | `Deferred::done_sync(&self, exit) -> bool`                                   | Add `#[must_use]`, plus `poll_sync(&self)` / `is_done_sync(&self)`.          |
| `Latch::make_unsafe(open)`                             | `Latch::new(open)` (plus `Latch::closed()`, `Latch::opened()`)               | Clear boolean-free convenience constructors alongside `Latch::new`.          |
| `Latch::open_unsafe(&self)`                            | `Latch::open_sync(&self) -> bool`                                            | Add `#[must_use]`.                                                           |
| `Latch::close_unsafe(&self)`                           | `Latch::close_sync(&self) -> bool`                                           | Add `#[must_use]`.                                                           |
| `Semaphore::make_unsafe(permits)`                      | `Semaphore::new(permits)`                                                    | Synchronous constructor; `Semaphore::make(permits)` stays effectful.         |
| _(missing)_                                            | `PartitionedSemaphore::new(permits)` & `PartitionedSemaphore::make(permits)` | Move `Semaphore::make_partitioned` onto `PartitionedSemaphore` itself.       |
| _(missing)_                                            | `Queue::new(capacity, strategy)` & `PubSub::new(capacity, strategy)`         | Symmetrical synchronous constructors alongside `make`/`bounded`/`unbounded`. |
| `Enqueue::offer_unsafe(&self, v)`                      | `Enqueue::offer_sync(&self, v) -> bool`                                      | Add `#[must_use]`.                                                           |
| `Enqueue::end_unsafe(&self)`                           | `Enqueue::end_sync(&self) -> bool`                                           | Add `#[must_use]`.                                                           |
| `Enqueue::fail_cause_unsafe(&self, cause)`             | `Enqueue::fail_cause_sync(&self, cause) -> bool`                             | Add `#[must_use]` plus `Enqueue::fail_sync(&self, error: E) -> bool`.        |
| `PubSub::publish_unsafe(&self, v)`                     | `PubSub::publish_sync(&self, v) -> bool`                                     | Add `#[must_use]`.                                                           |
| `CloseableScope::make(strategy)`                       | Add `CloseableScope::new(strategy)`                                          | Keep `CloseableScope::make(strategy)` effectful.                             |
| `Context::make(service)`                               | `Context::new(service)` (plus `Context::from_arc(Arc<S>)`)                   | Synchronous constructor (`C-CTOR`).                                          |
| `ManagedRuntime::make(layer)`                          | `ManagedRuntime::new(layer)`                                                 | Synchronous constructor (`C-CTOR`).                                          |
| `ManagedRuntime::make_with_memo_map(layer, memo)`      | `ManagedRuntime::with_memo_map(layer, memo)`                                 | Drops redundant `make_` prefix.                                              |
| `Fiber::poll_exit()` / `effect_rt::Fiber::poll_exit()` | `Fiber::poll(&self)`                                                         | Matches Rust's `poll()` convention for non-blocking status inspection.       |

##### `effect_rt` `*_unsafe` Remapping (19 methods)

| Current (`effect_rt`)                                                                              | Proposed (`effect_rt`, unprefixed types)                                                                                                        |
| -------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| `RawDeferred::complete_with_unsafe`                                                                | `Deferred::complete_with_sync`                                                                                                                  |
| `RawDeferred::poll_unsafe`                                                                         | `Deferred::poll`                                                                                                                                |
| `RawDeferred::is_done_unsafe`                                                                      | `Deferred::is_done`                                                                                                                             |
| `RawLatch::open_unsafe` / `close_unsafe` / `release_unsafe`                                        | `Latch::open_sync` / `close_sync` / `release_sync`                                                                                              |
| `RawSemaphore::release_unsafe` / `resize_unsafe`                                                   | `Semaphore::release_sync` / `resize_sync`                                                                                                       |
| `RawPartitionedSemaphore::release_unsafe`                                                          | `PartitionedSemaphore::release_sync` (plus effectful `release`)                                                                                 |
| `RawQueue::size_unsafe` / `offer_unsafe` / `fail_cause_unsafe` / `shutdown_unsafe` / `poll_unsafe` | `Queue::len_sync` / `offer_sync` / `fail_cause_sync` / `shutdown_sync` / `poll`                                                                 |
| `RawPubSub::size_unsafe` / `is_shutdown_unsafe` / `publish_unsafe`                                 | `PubSub::len_sync` / `is_shutdown` / `publish_sync` (plus `shutdown_sync`)                                                                      |
| `RawSubscription::remaining_unsafe` / `unsubscribe_unsafe`                                         | `Subscription::remaining_sync` / `unsubscribe_sync`                                                                                             |
| `RawScope::add_finalizer_now`                                                                      | `Scope::add_finalizer_sync` (accepting `impl Fn(&Exit) -> Effect + Send + Sync + 'static`, removing private `ExitFn` from the public signature) |

#### 1.2 Keyword-Dodging & Rust API Guidelines Audit

| Area                            | Current                                                                                                                                                                   | Proposed                                                                                                                                                                             | Rationale (Rust API Guidelines)                                                                                                                       |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| Keyword dodging                 | `Deferred::await_()` / `Latch::await_()`                                                                                                                                  | `Deferred::wait()` / `Latch::wait()`                                                                                                                                                 | Eliminates trailing-underscore keyword hacks; matches `Fiber::wait` and `std::sync::Condvar::wait`.                                                   |
| Keyword dodging                 | `Schedule::while_(pred)`                                                                                                                                                  | `Schedule::while_input(pred)`                                                                                                                                                        | Eliminates trailing underscore; leaves room for `while_output`.                                                                                       |
| Keyword dodging (`yield_!`)     | `yield_!(...)`                                                                                                                                                            | **Keep `yield_!(...)`**                                                                                                                                                              | `yield` is a reserved keyword in Rust 2024 and cannot be an unsuffixed macro name (`r#yield!` is noisier); `yield_!` is established Rust macro idiom. |
| `Option` / `Result` naming      | `Cause::find_error_option()` / `find_error()` / `find_defect()`                                                                                                           | `Cause::first_error() -> Option<&E>`, `Cause::first_defect() -> Option<&Defect>`, `Cause::first_interrupt() -> Option<Option<FiberId>>`                                              | Drops `_option` suffix (`C-WORD-ORDER`), aligns with `slice::first()` and Swift's `firstError`, and makes all three lookups consistent.               |
| `Option` / `Result` naming      | `Context::get_option::<S>()`                                                                                                                                              | `Context::try_get::<S>() -> Option<&S>`                                                                                                                                              | Pairs cleanly with `Context::get::<S>(&self) -> &S`.                                                                                                  |
| `Option` / `Result` naming      | `Effect::either()`                                                                                                                                                        | `Effect::result()`                                                                                                                                                                   | Rust's sum type is `Result<A, E>`, not Scala/Effect `Either`.                                                                                         |
| `Option` / `Result` naming      | `Effect::timeout_option(d)`                                                                                                                                               | `Effect::timeout_opt(d)` (or keep `timeout_option`—`Option` is native Rust)                                                                                                          | Consistent with `Result`/`Option` vocabulary; `timeout` returns `Result`-style `TimeoutError`.                                                        |
| Void vs. unit                   | `Effect::as_void()`                                                                                                                                                       | `Effect::discard()` (or `as_unit()`)                                                                                                                                                 | Rust has `()`, not `void`.                                                                                                                            |
| Monadic bind vs. fallible map   | `Effect::and_then(Fn(A) -> Result<B, E>)`                                                                                                                                 | `Effect::try_map(Fn(A) -> Result<B, E>)`                                                                                                                                             | In Rust (`Option`, `Result`, `FutureExt`), `and_then` is monadic bind (`flat_map`); `try_map` clearly denotes synchronous fallible mapping.           |
| Eager vs. lazy fallback         | `Effect::or_else(that: Effect)` / `Layer::or_else(that: Layer)`                                                                                                           | `or(that)` for eager value; `or_else(\|\| ...)` for lazy closure                                                                                                                     | Matches `Option::or`/`or_else` and `Result::or`/`or_else`.                                                                                            |
| Adjective consistency           | `Effect::fork_detach` / `fork_detach_with`                                                                                                                                | `Effect::fork_detached` / `fork_detached_with`                                                                                                                                       | Matches `fork_scoped` and Swift's `forkDetached`.                                                                                                     |
| `as_*` vs. borrow (`C-CONV`)    | `CloseableScope::as_scope(&self) -> Scope`                                                                                                                                | `CloseableScope::scope(&self) -> &Scope` + `impl AsRef<Scope>` + `impl From<CloseableScope> for Scope`                                                                               | `as_*` must return a cheap borrow, not an owned clone.                                                                                                |
| Getter prefix (`C-GETTER`)      | `Context::get_reference::<Ref>()`                                                                                                                                         | `Context::reference::<Ref>()`                                                                                                                                                        | Matches `Effect::reference::<Ref>()` and `C-GETTER`.                                                                                                  |
| Predicates                      | `has_fails`, `has_dies`, `has_interrupts`, `has_interrupts_only` (on `Cause`, `Exit`, `effect_rt::Cause`)                                                                 | `has_failure`, `has_defect`, `has_interruption`, `is_interrupted_only`                                                                                                               | Idiomatic English predicates (`C-GETTER`).                                                                                                            |
| Collections                     | `Queue::size`, `PubSub::size`, `FiberMap::size`, `FiberSet::size`, `FiberMap::has`, `effect_rt::FiberRegistry::{size, has}`                                               | `len` (plus `is_empty`) and `contains_key`                                                                                                                                           | Standard Rust collection vocabulary (`Vec`, `HashMap`, `VecDeque`).                                                                                   |
| Boolean flags (`C-CUSTOM-TYPE`) | `FiberHandle::run(eff, only_if_missing: bool)` / `FiberMap::run(key, eff, only_if_missing: bool)`                                                                         | `RunPolicy::Replace` / `RunPolicy::KeepExisting` (or `run` + `run_if_missing`)                                                                                                       | Eliminates opaque `false`/`true` arguments at call sites.                                                                                             |
| Missing log level helper        | `LogLevel::Trace` has no `Effect::log_trace`                                                                                                                              | Add `Effect::log_trace(message)`                                                                                                                                                     | Completes parity across all `LogLevel` variants.                                                                                                      |
| `ForkOptions` naming            | `ForkOptions::with_uninterruptible(ForkInterruptibility::Interruptible)`                                                                                                  | `ForkOptions::with_interruptibility(ForkInterruptibility)`                                                                                                                           | Eliminates double-negative call sites.                                                                                                                |
| `effect_testing` ergonomics     | `TestClock::adjust(duration)`, `TestClock::sleepers() -> usize`, no `TestLogger::layer`/`clear`, no `TestExecutor::layer`, `TestClock::current_time()` vs. `Clock::now()` | `TestClock::advance(duration)`, `TestClock::pending_sleepers() -> usize`, add `TestLogger::layer()`/`clear()` and `TestExecutor::layer()`, add `TestRandom::feed_*_sync(&self, ...)` | Aligns with Swift `CS-0001` (`TestClock.advance`) and ensures consistent naming and composability outside `run_effect_test`.                          |

#### 1.3 Soundness, `#[must_use]`, and Standard Trait Fixes

The workspace audit also surfaced four concrete soundness and ergonomics defects to fix in the same pass:

1. **Close the unconstrained-`C` soundness hole in `Effect::async_callback`:** Today `Effect::async_callback<C>(register: impl Fn(Resume<A, E>) -> Option<Effect<(), Infallible, C>> + ...)` leaves `C` completely unconstrained, allowing a canceler to request arbitrary services not in `R` and die at runtime. Constrain the canceler to `Effect<(), Infallible, R>` (matching `ensuring`).
2. **Remove the unnecessary `E: Clone` bound on `Effect::timeout`:** Calling `Effect::fail_sync(|| E::from(TimeoutError))` instead of `Effect::fail(E::from(TimeoutError))` eliminates the `E: Clone` bound so non-`Clone` error types can use `.timeout(...)`.
3. **Add type-level `#[must_use]` to all lazy/result types and collection trait methods:** Mark `Effect`, `ScopedEffect`, `Layer`, `Schedule`, `Exit`, `Fiber`, `effect_rt::Effect`, and `effect_rt::Layer` as `#[must_use]`, and add `#[must_use]` to all methods of `Enqueue`, `Dequeue`, and iterator-returning methods (`Cause::failures`, `Cause::defects`, `effect_rt::Context::keys`). Today `queue.offer(x);` compiles with zero warnings because neither `Enqueue::offer` nor `Effect` carries `#[must_use]`.
4. **Complete standard trait implementations & prelude exports:**
   - Implement `std::error::Error` for `Cause<E>`, `TypeMismatchDefect`, `RawAwaitInsideEffectGenDefect`, and `AsyncInRunSyncDefect`, and implement `Error::source()` on `RunError`.
   - Derive/implement `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash` on `Single<S>`, `ServiceWitness<S>`, and `#[layer]` structs.
   - Implement `Default` on `Cause<E>`, `Context<NoRequirements>`, `Layer<NoRequirements, E, In>`, `LogLevel` (`Info`), `effect_rt::Scope`, `TestClock`, and `TestRandom`.
   - Add idiomatic `From` conversions: `Exit<A, E> -> Result<A, Cause<E>>`, `Result<A, E> -> Exit<A, E>`, `Result<A, E> -> Effect<A, E, R>`, `Exit<A, E> -> Effect<A, E, R>`, `Fiber<A, E> -> SharedFiber<A, E>`, `CloseableScope -> Scope`, `Cron -> Schedule`.
   - Accept `impl IntoIterator` (instead of `Vec`) in `Cause::from_reasons`, `effect_rt::Effect::{all, race_all, race_first}`, `effect_rt::Layer::merge_all`, `effect_rt::Queue::offer_all`, and `effect_rt::PubSub::publish_all`.
   - Re-export `Effectful`, `ScopeKind`, `Unscoped`, `Scoped`, `Worker`, `QueueError`, `QueueStrategy`, `Subscription`, `SynchronizedRef`, `PartitionedSemaphore`, `SharedFiber`, `InterruptHandle`, `FiberHandle`, `FiberMap`, `FiberSet`, `TimeoutError`, `LogLevel`, `CloseableScope`, `ExecutionStrategy`, `ForkOptions`, and `Cron` cleanly (adding the everyday types—especially `Effectful` and `Worker`—to `effect_std::prelude` and `core_effect::prelude`).

---

### 2. Auto-Derived `<module_path>::<Name>` Identifiers for Bare `#[effect_fn]` and `#[service]`

#### 2.1 Bare `#[effect_fn]`

Today, `#[effect_fn]` without a string argument omits `.with_span(...)` completely. Under this proposal:

- **Bare `#[effect_fn]` and `#[effect_fn(requires(A, B))]`** automatically wrap the returned effect in:
  ```rust
  .with_span(::core::concat!(::core::module_path!(), "::", ::core::stringify!(#fn_ident)))
  ```
  For `fn load_cart(...)` inside `mod cart` of crate `my_shop`, this evaluates at compile time (zero runtime allocation of the string format) to `"my_shop::cart::load_cart"`.
- **Explicit override `#[effect_fn("custom_name")]` and `#[effect_fn("custom_name", requires(A, B))]`** continue to use the exact caller-supplied string literal `"custom_name"`.
- **Explicit span opt-out `#[effect_fn(no_span)]` and `#[effect_fn(no_span, requires(A, B))]`** omit `.with_span(...)` entirely for hot-path helpers that want `#[effect_fn]` authoring syntax without creating a span. Passing both an explicit span string and `no_span` (e.g., `#[effect_fn("name", no_span)]`) is rejected with a clear compile-time error.
- **Unified `Tracer` dispatch for `ScopedEffect`:** Today `effect_macros` routes `ScopedEffect` spans through `__private::scoped_with_span`, which calls `RawEffect::with_span` directly and bypasses `Tracer`. Routing both `Effect` and `ScopedEffect` through `Effectful::with_span` fixes this bug so `#[effect_fn]` on a `ScopedEffect`-returning function reports spans to `Tracer` identically to `Effect`.
- **Documented Rust proc-macro limitation:** Unlike Swift's `MacroExpansionContext.lexicalContext`, Rust's `proc_macro` API only passes the annotated `ItemFn` tokens to an attribute macro and does not expose enclosing `impl Foo` blocks. Consequently, bare `#[effect_fn]` on a method `fn load_cart(&self, ...)` inside `impl CartController` derives `concat!(module_path!(), "::load_cart")` (e.g., `"my_shop::cart::load_cart"`), **not** `"my_shop::cart::CartController::load_cart"`. Callers who want the type name included in a method's span pass an explicit override: `#[effect_fn("CartController::load_cart")]`. This limitation will be documented prominently in `#[effect_fn]`'s rustdoc and in `guides/`.

#### 2.2 Bare `#[service]`

Today, `#[service]` rejects an empty attribute argument and mandates a string literal (`#[service("namespace/Name")]`). Under this proposal:

- **Bare `#[service]`** (on a `trait`, `struct`, or `enum`) automatically generates:
  ```rust
  const ID: &'static str = ::core::concat!(::core::module_path!(), "::", ::core::stringify!(#ident));
  ```
  Renaming or moving a service automatically keeps its identifier in sync without stale string literals.
- **Explicit override `#[service("shop/CartStore")]`** remains fully supported whenever a stable, cross-crate, or cross-runtime identifier is required (e.g., matching a TypeScript or Swift service ID in conformance tests or serialized diagnostics).

---

### 3. Rename `#[environment]` → `#[layer]`

Rename the `#[environment]` attribute macro in `effect_macros` (and its re-exports in `effect_std`, `effect_std::prelude`, `core_effect`, and `core_effect::prelude`) to `#[layer]`:

```rust
#[layer]
pub struct AppLayer(dyn CartStore, PricingConfig);

let app_layer: Layer<AppLayer, StoreError> =
    AppLayer::layer(store.into_layer(), config.into_layer());
```

Design notes:

- **No namespace collision in Rust:** Rust places attribute macros in the macro namespace and structs/traits in the type namespace, so `#[layer]` coexists cleanly with `Layer<Out, E, In>` in `core_effect::prelude::*` without ambiguity (just as `#[service]` already coexists with `Service`).
- **Keep `AppLayer::layer(...)` as the generated constructor name:** Because `AppLayer::layer(...)` returns `Layer<AppLayer, E, RIn>` rather than `AppLayer`, naming it `::layer(...)` obeys Rust's `C-CTOR` guideline (`new` returns `Self`) and reads naturally at call sites.
- **Add `Clone` + `Copy` impls:** Every field of a `#[layer]` struct is a `ServiceWitness<S>`, which is `Copy`; generating `Clone` and `Copy` alongside `Debug` removes unnecessary friction when passing witness types generically.
- **Support `dyn Trait` fields:** Extend `parameter_name` in `crates/effect_macros/src/environment.rs` (renamed to `layer.rs`) to extract the snake-cased parameter name from `syn::Type::TraitObject` (`dyn shop::CartStore` → `cart_store`) as well as `syn::Type::Path`.

---

### 4. Trait-Based `#[service]` Support (Alongside `struct` / `enum`)

Extend `Service`, `ServiceWitness`, `Has`, `Single`, `Context`, `Layer`, `Effect`, and `#[service]` to support Rust traits backed by `Arc<dyn Trait>`, while keeping full `struct` and `enum` support for lightweight value/configuration services.

#### 4.1 `?Sized` Relaxation on `Service` & Uniform `Arc<S>` Storage

```rust
pub trait Service: Send + Sync + 'static {
    const ID: &'static str;
}

pub struct ServiceWitness<S: Service + ?Sized> {
    _private: (),
    _marker: PhantomData<fn() -> S>,
}

pub trait Has<S: Service + ?Sized>: 'static {
    #[must_use]
    fn witness(&self) -> ServiceWitness<S>;
}

pub struct Single<S: Service + ?Sized>(ServiceWitness<S>);
```

Because `Arc<S>` is `Sized + Send + Sync + 'static` even when `S: ?Sized` (e.g., `S = dyn CartStore`), `effect_std` stores `Arc<S>` uniformly inside `effect_rt::Context` (`Arc::new(arc_s)` erased to `Arc<dyn Any + Send + Sync>`):

- `Context::get<S: Service + ?Sized>(&self) -> &S where R: Has<S>` downcasts to `&Arc<S>` and dereferences to `&S` (`&dyn CartStore` for traits, `&PricingConfig` for structs).
- `Context::try_get<S: Service + ?Sized>(&self) -> Option<&S>` returns `Option<&S>`.
- `Effect::service<S: Service + ?Sized>() -> Effect<Arc<S>, E, R> where R: Has<S>` clones the `Arc<S>` (`Arc<dyn CartStore>` for traits, `Arc<PricingConfig>` for structs).
- `Layer<Single<S>, E, In>` keeps `succeed(S)`, `sync(...)`, `effect(Effect<S, ...>)`, and `scoped(ScopedEffect<S, ...>)` for `S: Service` (`Sized`), and adds `succeed_arc(Arc<S>)`, `effect_arc(Effect<Arc<S>, ...>)`, and `scoped_arc(ScopedEffect<Arc<S>, ...>)` for `S: Service + ?Sized`.
- `Effectful::provide_service_arc(Arc<S>)` complements `provide_service(S)` for single-service provision of trait objects.

#### 4.2 Macro Expansion for `#[service]` on a `trait`

Given:

```rust
#[service]
pub trait CartStore: Send + Sync {
    fn find(&self, id: &str) -> Effect<Option<Cart>, StoreError>;
}
```

`#[service]` verifies the trait has no generics (matching `struct`/`enum` services), keeps the trait 100% dyn-compatible, and expands to:

1. **Dyn-compatible `where Self: Sized + 'static` default helper methods on the trait itself** (so every concrete implementor inherits them with zero extra trait imports and zero `impl` boilerplate):
   ```rust
   pub trait CartStore: Send + Sync {
       fn find(&self, id: &str) -> Effect<Option<Cart>, StoreError>;

       /// Wraps this concrete implementation as a [`Layer`] providing `dyn CartStore`.
       #[must_use]
       fn into_layer<E, In>(self) -> ::effect_std::Layer<::effect_std::Single<dyn CartStore>, E, In>
       where
           Self: ::core::marker::Sized + 'static,
           E: ::core::marker::Send + ::core::marker::Sync + 'static,
           In: 'static,
       {
           ::effect_std::Layer::succeed_arc(::std::sync::Arc::new(self) as ::std::sync::Arc<dyn CartStore>)
       }

       /// A layer providing `service` as `dyn CartStore`, shared by every use.
       #[must_use]
       fn layer<E, In>(service: Self) -> ::effect_std::Layer<::effect_std::Single<dyn CartStore>, E, In>
       where
           Self: ::core::marker::Sized + 'static,
           E: ::core::marker::Send + ::core::marker::Sync + 'static,
           In: 'static,
       {
           ::effect_std::Layer::succeed_arc(::std::sync::Arc::new(service) as ::std::sync::Arc<dyn CartStore>)
       }

       /// A layer providing the concrete `CartStore` produced by `effect`.
       #[must_use]
       fn layer_effect<E, In>(
           effect: ::effect_std::Effect<Self, E, In>,
       ) -> ::effect_std::Layer<::effect_std::Single<dyn CartStore>, E, In>
       where
           Self: ::core::marker::Sized + 'static,
           E: ::core::marker::Send + ::core::marker::Sync + 'static,
           In: 'static,
       {
           ::effect_std::Layer::effect_arc(
               ::effect_std::Effectful::map(effect, |s| ::std::sync::Arc::new(s) as ::std::sync::Arc<dyn CartStore>),
           )
       }

       /// A layer providing the concrete `CartStore` produced by `scoped`, releasing acquired resources on disposal.
       #[must_use]
       fn layer_scoped<E, In>(
           scoped: ::effect_std::ScopedEffect<Self, E, In>,
       ) -> ::effect_std::Layer<::effect_std::Single<dyn CartStore>, E, In>
       where
           Self: ::core::marker::Sized + 'static,
           E: ::core::marker::Send + ::core::marker::Sync + 'static,
           In: 'static,
       {
           ::effect_std::Layer::scoped_arc(
               ::effect_std::Effectful::map(scoped, |s| ::std::sync::Arc::new(s) as ::std::sync::Arc<dyn CartStore>),
           )
       }
   }
   ```
2. **`impl Service for dyn CartStore`** (requires `CartStore: Send + Sync`, so `dyn CartStore`—meaning `dyn CartStore + 'static`—satisfies `Send + Sync + 'static` without forcing `+ Send + Sync` at every call site):
   ```rust
   impl ::effect_std::Service for dyn CartStore {
       const ID: &'static str = ::core::concat!(::core::module_path!(), "::", ::core::stringify!(CartStore));
   }
   ```
3. **Inherent `impl dyn CartStore`** mirroring `struct`/`enum` service helpers (`get`, `use_effect`, `use_sync`, `layer_arc`), and adding `into_layer(self)` to `struct`/`enum` services for complete symmetry.

This gives concrete implementors crisp, ergonomic layer construction without any synthetic sibling type names (like `CartStoreService`):

- `SqliteCartStore::new().into_layer()`
- `CartStore::layer(InMemoryCartStore::new())` (disambiguates cleanly if a struct implements two `#[service]` traits)
- `SqliteCartStore::layer_scoped(scoped_effect! { ... })`
- `<dyn CartStore>::layer_arc(existing_arc)`
- `<dyn CartStore>::get()` / `yield_!(dyn CartStore)`

#### 4.3 Macro Integration for `dyn Trait` Services

- **`yield_!(dyn CartStore)`:** `crates/effect_macros/src/yields.rs` recognizes `syn::Type::TraitObject` (`dyn CartStore`, `dyn shop::CartStore`) unambiguously (no Rust expression starts with `dyn`) and emits `__effect_yielder.service::<dyn CartStore>().await`, returning `Arc<dyn CartStore>`.
- **`#[effect_fn(requires(dyn CartStore, PricingConfig))]`:** `effect_fn.rs` already parses `requires(...)` as `Vec<syn::Type>`, emitting `R: Has<dyn CartStore> + Has<PricingConfig>`.
- **`#[layer] pub struct AppLayer(dyn CartStore, PricingConfig);`:** Rewrites fields to private `ServiceWitness<dyn CartStore>` and `ServiceWitness<PricingConfig>` (both `Sized + Copy`).
- **`merge_layers!`, `provide!`, and `provide_service!`:** Support `dyn Trait` in explicit `dyn CartStore => expr` and `remaining: [dyn CartStore, ...]` positions; in `provide_service!(dyn CartStore => expr, in: eff, remaining: [...])`, route through a `provide_service_arc_retyped` helper accepting `Arc<dyn CartStore>` (or `Arc::new(concrete) as Arc<dyn CartStore>`).

_(Verified with `rustc 1.100.0 --edition=2024` under `#![forbid(unsafe_code)]`.)_

---

### 5. `Effectful` Trait for Shared Combinators

#### 5.1 `ScopeKind` GAT + `CombineScope` Lattice

Rust's Generic Associated Types let `Effectful` share every combinator implementation **once** across `Effect<A, E, R>`, `ScopedEffect<A, E, R>`, and custom user `Effectful` types without code duplication and without ever letting a `ScopedEffect` silently drop its `Scope`:

```rust
mod sealed {
    pub trait Sealed {}
}

/// Type-level scope marker distinguishing unscoped effects from scoped effects.
pub trait ScopeKind: sealed::Sealed + 'static {
    /// Concrete effect type for this scope kind: [`Effect`] or [`ScopedEffect`].
    type Output<A, E, R>;

    #[doc(hidden)]
    fn into_raw<A, E, R>(output: Self::Output<A, E, R>) -> effect_rt::Effect;

    #[doc(hidden)]
    fn from_raw_unchecked<A, E, R>(raw: effect_rt::Effect) -> Self::Output<A, E, R>;
}

/// Marker for effects that do not require an enclosing [`Scope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unscoped {}

/// Marker for effects that acquire resources bound to an enclosing [`Scope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scoped {}

impl sealed::Sealed for Unscoped {}
impl ScopeKind for Unscoped {
    type Output<A, E, R> = Effect<A, E, R>;
    fn into_raw<A, E, R>(output: Effect<A, E, R>) -> effect_rt::Effect { output.into_raw() }
    fn from_raw_unchecked<A, E, R>(raw: effect_rt::Effect) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(raw)
    }
}

impl sealed::Sealed for Scoped {}
impl ScopeKind for Scoped {
    type Output<A, E, R> = ScopedEffect<A, E, R>;
    fn into_raw<A, E, R>(output: ScopedEffect<A, E, R>) -> effect_rt::Effect { output.into_raw() }
    fn from_raw_unchecked<A, E, R>(raw: effect_rt::Effect) -> ScopedEffect<A, E, R> {
        ScopedEffect::from_raw_unchecked(raw)
    }
}

/// Computes the resulting [`ScopeKind`] when composing two effects.
///
/// Only `Unscoped + Unscoped` stays `Unscoped`; any composition involving `Scoped` produces
/// `Scoped`, guaranteeing that resource scopes can never be dropped silently.
pub trait CombineScope<Other: ScopeKind>: ScopeKind {
    type Combined: ScopeKind;
}

impl CombineScope<Unscoped> for Unscoped { type Combined = Unscoped; }
impl CombineScope<Scoped>   for Unscoped { type Combined = Scoped; }
impl CombineScope<Unscoped> for Scoped   { type Combined = Scoped; }
impl CombineScope<Scoped>   for Scoped   { type Combined = Scoped; }
```

#### 5.2 The `Effectful` Trait

```rust
pub trait Effectful {
    type Success: Send + 'static;
    type Failure: Send + Sync + 'static;
    type Requirements: 'static;
    type Scope: ScopeKind;

    /// Converts this value into the concrete [`Effect`] or [`ScopedEffect`] for [`Self::Scope`].
    #[must_use]
    fn into_effect(
        self,
    ) -> <Self::Scope as ScopeKind>::Output<Self::Success, Self::Failure, Self::Requirements>;

    /// Erases this effect into an [`effect_rt::Effect`], for low-level runtime interop.
    #[must_use]
    fn into_raw(self) -> effect_rt::Effect
    where
        Self: Sized,
    {
        Self::Scope::into_raw(self.into_effect())
    }

    // Shared combinators (single implementation for Effect, ScopedEffect, and custom Effectful types):
    #[must_use]
    fn map<B: Send + 'static>(
        self,
        f: impl Fn(Self::Success) -> B + Send + Sync + 'static,
    ) -> <Self::Scope as ScopeKind>::Output<B, Self::Failure, Self::Requirements>
    where
        Self: Sized,
    { ... }

    #[must_use]
    fn flat_map<Next>(
        self,
        f: impl Fn(Self::Success) -> Next + Send + Sync + 'static,
    ) -> <<Self::Scope as CombineScope<Next::Scope>>::Combined as ScopeKind>::Output<
        Next::Success,
        Self::Failure,
        Self::Requirements,
    >
    where
        Self: Sized,
        Next: Effectful<Failure = Self::Failure, Requirements = Self::Requirements>,
        Self::Scope: CombineScope<Next::Scope>,
    { ... }

    // Same pattern for:
    // - Transform & sequencing: `as_value`, `discard`, `try_map`, `tap`, `tap_error`,
    //   `tap_cause`, `tap_defect`, `zip`, `zip_left`, `zip_right`, `delay`, `with_span`
    // - Error recovery: `map_error`, `catch`, `catch_if`, `catch_cause`, `catch_defect`,
    //   `or`, `or_else`, `or_die`, `result`, `option`, `exit`, `flip`, `ignore`, `sandbox`, `unsandbox`
    // - Lifecycle & observability: `interruptible`, `uninterruptible`, `disconnect`, `ensuring`,
    //   `on_exit`, `on_error`, `on_interrupt`, `locally`, `annotate_logs`, `with_log_span`
    // - Repetition & timeouts: `retry`, `retry_n`, `repeat`, `repeat_n`, `timeout`,
    //   `timeout_opt`, `timeout_or_else`
    // - Requirements & layers: `widen`, `provide`, `provide_local`, `provide_with_error`,
    //   `provide_service`, `provide_service_arc`, `provide_context`
    // - Unscoped-only concurrency (`where Self: Effectful<Scope = Unscoped>`):
    //   `fork_child`, `fork_child_with`, `fork_detached`, `fork_detached_with`,
    //   `fork_scoped`, `fork_scoped_with`, `fork_in`, `fork_in_with`, `race`
}
```

#### 5.3 Key Design Properties

- **Sound by construction (`into_effect` instead of requiring `into_raw`):** Requiring `into_effect` rather than `into_raw` means custom user `Effectful` types stay 100% inside safe, high-level `effect_std` / `core_effect`, cannot forge `Requirements` or `ServiceWitness`, and never need to import `effect_rt`. For `Effect` and `ScopedEffect`, `into_effect(self)` is a zero-cost identity function.
- **Automatic scope promotion eliminates `ScopedEffect::from(...)` boilerplate:** Calling `scoped.flat_map(|res| unscoped_effect)` or `unscoped.flat_map(|_| Effect::acquire_release(...))` automatically resolves via `CombineScope` to `ScopedEffect<...>`, eliminating manual `ScopedEffect::from(...)` conversions while preserving the invariant that a `ScopedEffect` can only shed `Scoped` via `Effect::scoped(...)` or `ScopedEffect::provide_scope(&scope)`.
- **Generic consumers accept `impl Effectful`:**
  - `Yielder::run` accepts `impl Effectful<Failure = E, Requirements = R, Scope = Unscoped>` (rejecting `ScopedEffect` inside `effect!` at compile time, with `#[diagnostic::on_unimplemented]`).
  - `ScopedYielder::run` accepts any `impl Effectful<Failure = E, Requirements = R>` (both `Unscoped` and `Scoped`), eliminating the internal `__private::ScopedYieldable` helper trait.
  - `Effect::all`, `Effect::for_each`, `Effect::race_all`, `ManagedRuntime::run*`, and `Worker::run*` accept `impl Effectful<Scope = Unscoped, ...>`; `Effect::scoped` accepts `impl Effectful<Scope = Scoped, ...>`.
- **Why `Exit`, `Cause`, `Layer`, and `Schedule` do NOT implement `Effectful`:** These are strict values (`Exit`, `Cause`) or dependency/recurrence recipes (`Layer`, `Schedule`) whose `.map` / `.catch` / `.retry` return `Exit`, `Cause`, `Layer`, or `Schedule` rather than a lazy `Effect`. Implementing `Effectful` on them would cause method-resolution ambiguity with their own combinators. Converting `Exit` to an `Effect` uses `Effect::from(exit)` / `Effect::from_exit(exit)`.
- **Prelude visibility:** `Effectful` (along with `ScopeKind`, `Unscoped`, `Scoped`, and `CombineScope`) is re-exported in both `effect_std::prelude` and `core_effect::prelude` so callers using `use core_effect::prelude::*;` or `use effect_std::prelude::*;` immediately get the full combinator suite on `Effect`, `ScopedEffect`, and custom `Effectful` types.

_(Verified with `rustc 1.100.0 --edition=2024` under `#![forbid(unsafe_code)]`, including type inference across `Effect`, `ScopedEffect`, mixed chains, and custom `Effectful` structs.)_

---

### 6. Remove `Raw*` Prefixes Inside `effect_rt`

Rename all 19 type-erased `Raw*` types in `effect_rt` to plain, unprefixed names—matching `CoreEffect::Effect` in Swift `CS-0001`—disambiguated via module paths (`effect_rt::Effect` / `core_effect::rt::Effect` vs. `effect_std::Effect` / `core_effect::Effect`):

| Current (`effect_rt`)        | Proposed (`effect_rt`)    | Facade Path (`core_effect`)                |
| ---------------------------- | ------------------------- | ------------------------------------------ |
| `RawEffect`                  | `Effect`                  | `core_effect::rt::Effect`                  |
| `RawCause`                   | `Cause`                   | `core_effect::rt::Cause`                   |
| `RawCauseAnnotations`        | `CauseAnnotations`        | `core_effect::rt::CauseAnnotations`        |
| `RawFailure`                 | `Failure`                 | `core_effect::rt::Failure`                 |
| `RawReason`                  | `Reason`                  | `core_effect::rt::Reason`                  |
| `RawExit`                    | `Exit`                    | `core_effect::rt::Exit`                    |
| `RawFiber`                   | `Fiber`                   | `core_effect::rt::Fiber`                   |
| `RawFiberRegistry<K>`        | `FiberRegistry<K>`        | `core_effect::rt::FiberRegistry<K>`        |
| `RawScope`                   | `Scope`                   | `core_effect::rt::Scope`                   |
| `RawContext`                 | `Context`                 | `core_effect::rt::Context`                 |
| `RawLayer`                   | `Layer`                   | `core_effect::rt::Layer`                   |
| `RawDeferred`                | `Deferred`                | `core_effect::rt::Deferred`                |
| `RawLatch`                   | `Latch`                   | `core_effect::rt::Latch`                   |
| `RawSemaphore`               | `Semaphore`               | `core_effect::rt::Semaphore`               |
| `RawPartitionedSemaphore<K>` | `PartitionedSemaphore<K>` | `core_effect::rt::PartitionedSemaphore<K>` |
| `RawQueue`                   | `Queue`                   | `core_effect::rt::Queue`                   |
| `RawPubSub`                  | `PubSub`                  | `core_effect::rt::PubSub`                  |
| `RawSubscription`            | `Subscription`            | `core_effect::rt::Subscription`            |
| `RawValue`                   | `Value`                   | `core_effect::rt::Value`                   |

Explicit non-renames & preservation guarantees:

- **`RawAwaitInsideEffectGenDefect` is NOT stripped of `Raw`:** Here `Raw` refers to calling a raw Rust `.await` inside an `Effect::generator` future—not to a type-erased `effect_rt` value. Keeping the name preserves its exact diagnostic meaning.
- **Crate names remain unchanged:** `core_effect` remains the single-dependency facade over `effect_rt`, `effect_std`, `effect_macros`, and `effect_testing`. Because `core_effect` exposes `effect_std::*` at its root and `effect_rt` under `core_effect::rt`, there is zero root-level symbol collision for facade users.
- **Boundary interop methods (`into_raw` / `as_raw` / `from_raw`) remain `*_raw`:** Even with `Raw*` stripped from `effect_rt` type names, keeping `into_raw`, `as_raw`, and `from_raw` on `effect_std` types (`Effect`, `ScopedEffect`, `Scope`, `Fiber`, `Layer`, `Context`, `Worker`) follows idiomatic Rust low-level interop naming (analogous to `IntoRawFd` / `from_raw`). Also add missing `ScopedEffect::as_raw` and `ScopedEffect::from_raw` for boundary symmetry with `Effect`.

---

### 7. Tokio Counterparts for `FIFOExecutor` and `actor Worker`

#### 7.1 Why Tokio's `current_thread` Runtime Alone Is Not Strictly FIFO

Tokio's `current_thread` scheduler (and `LocalSet`) uses a **LIFO slot optimization**: when task A wakes task B, Tokio places B into a one-element LIFO slot so B runs ahead of previously queued ready tasks. While Tokio has a `disable_lifo_slot()` builder knob, it remains gated behind `#[cfg(tokio_unstable)]` in Tokio 1.x and cannot be used by a stable crates.io library. Consequently, neither `TokioScheduler` nor the current `effect_testing::TestExecutor` guarantees strict FIFO turn ordering matching JavaScript's job queue (`core-effect-ts`) or Swift's `CoreEffect::FIFOExecutor` (`core-effect-swift`).

#### 7.2 `effect_rt::FifoScheduler`

`FifoScheduler` implements `effect_rt::Scheduler` on 100% stable Tokio and `#![forbid(unsafe_code)]`:

- **Explicit FIFO ready queue:** Owns an `Arc<FifoInner>` containing a `Mutex<VecDeque<Arc<FifoTask>>>` ready queue, an active-task counter, and a `tokio::sync::Notify` (`wake_driver`).
- **Zero-`unsafe` `std::task::Wake` task wrapper:** Each fiber task submitted to `FifoScheduler::spawn(task: BoxFuture<()>)` is wrapped in `Arc<FifoTask>` implementing `std::task::Wake` with an atomic 5-state machine (`IDLE`, `QUEUED`, `RUNNING`, `RUNNING_REQUEUED`, `DONE`):
  - `spawn` wraps `task` in `QUEUED` state, pushes it to the **back** of `ready`, and calls `wake_driver.notify_one()`.
  - `FifoTask::wake_by_ref` transitions `IDLE → QUEUED` (pushing strictly to the **back** of `ready` and notifying `wake_driver`) or `RUNNING → RUNNING_REQUEUED` (so after `poll()` returns `Poll::Pending`, the driver immediately pushes the task to the **back** of `ready`).
  - `FifoScheduler::yield_now()` returns a 1-poll `YieldOnce` future that calls `cx.waker().wake_by_ref()` before returning `Poll::Pending`, guaranteeing that yielding places the fiber strictly behind every other currently ready fiber.
- **Single driver loop on a Tokio `LocalSet`:** `FifoScheduler::new()` returns `(FifoScheduler, FifoDriver)`. Running `driver.drive().await` inside a `tokio::task::LocalSet` on a `current_thread` Tokio runtime pops tasks from the **front** of `ready` one turn at a time and polls each with `Waker::from(Arc::clone(&task))`. Because Tokio only schedules the single driver task—never individual fibers—Tokio's LIFO slot cannot reorder fiber turns. When `ready` drains empty, `drive()` awaits `wake_driver.notified().await` (letting Tokio's I/O and timer reactor fire `tokio::time::sleep`, sockets, channels, and `Notify` wakers, which re-enqueue the woken `FifoTask` onto the back of `ready`).
- **Deterministic quiescence:** Because `FifoScheduler` owns the exact `ready` queue and active-task count, it knows precisely when all tasks are parked or finished—allowing `effect_testing::TestExecutor` to build directly on `FifoScheduler` so tests gain strict FIFO turn ordering in addition to virtual-time quiescence.
- **Note on `fork::spawn` eager pre-poll:** When `ForkOptions::start_immediately` is `false` (or under FIFO-ordered spawning), tasks enter the back of `ready` in exact fork order. We should also fix `fork::spawn`'s `start_immediately = true` pre-poll (which today polls once with `Waker::noop()`) so no custom future can lose a wakeup registration before entering the scheduler.

#### 7.3 `effect_rt::Worker` and Typed `effect_std::Worker`

`Worker` is the canonical Tokio actor-style counterpart to Swift's `actor Worker` (`CS-0001`):

```rust
// In `effect_rt`:
#[derive(Clone, Debug)]
pub struct Worker { /* Arc<WorkerInner> with mpsc::UnboundedSender<WorkerCommand> + JoinHandle */ }

impl Worker {
    /// Spawns a dedicated OS thread hosting a `current_thread` Tokio runtime, `LocalSet`,
    /// and `FifoScheduler`, named `label`.
    ///
    /// # Errors
    /// Returns an `io::Error` if the OS thread or Tokio runtime cannot be created.
    pub fn new(label: impl Into<String>) -> std::io::Result<Self>;

    #[must_use]
    pub fn label(&self) -> &str;

    /// Runs `effect` on this worker's isolated `FifoScheduler` with `context` (injecting
    /// `references::SCHEDULER`), returning its `Exit`. Dropping the returned future sends
    /// cooperative interruption to the worker fiber so uninterruptible finalizers still run.
    pub fn run(&self, effect: Effect, context: Context) -> WorkerRunFuture;

    /// Forks `effect` onto this worker's `FifoScheduler` and returns its `Fiber` handle.
    #[must_use]
    pub fn run_fork(&self, effect: Effect, context: Context) -> Arc<Fiber>;

    /// Gracefully stops accepting new work, waits for active fibers to drain (or interrupts on
    /// shutdown policy), stops the driver loop, and joins the OS thread via `spawn_blocking`
    /// so calling `.shutdown().await` never blocks a Tokio worker thread. Idempotent.
    /// On this worker's own thread, requests the stop and returns without joining itself.
    pub async fn shutdown(&self);
}
```

And in `effect_std` (re-exported in `core_effect` and `core_effect::prelude`):

```rust
#[derive(Clone, Debug)]
pub struct Worker {
    raw: effect_rt::Worker,
}

impl Worker {
    pub fn new(label: impl Into<String>) -> std::io::Result<Self>;

    #[must_use]
    pub fn label(&self) -> &str;

    pub async fn run<Eff>(&self, effect: Eff) -> Result<Eff::Success, RunError<Eff::Failure>>
    where
        Eff: Effectful<Requirements = NoRequirements, Scope = Unscoped>;

    pub async fn run_exit<Eff>(&self, effect: Eff) -> Exit<Eff::Success, Eff::Failure>
    where
        Eff: Effectful<Requirements = NoRequirements, Scope = Unscoped>;

    pub async fn run_with<Eff>(
        &self,
        effect: Eff,
        context: Context<Eff::Requirements>,
    ) -> Result<Eff::Success, RunError<Eff::Failure>>
    where
        Eff: Effectful<Scope = Unscoped>;

    pub async fn run_exit_with<Eff>(
        &self,
        effect: Eff,
        context: Context<Eff::Requirements>,
    ) -> Exit<Eff::Success, Eff::Failure>
    where
        Eff: Effectful<Scope = Unscoped>;

    pub async fn shutdown(&self);

    #[must_use]
    pub fn into_raw(self) -> effect_rt::Worker;

    #[must_use]
    pub fn as_raw(&self) -> &effect_rt::Worker;
}
```

Key operational guarantees:

- **Dedicated OS thread + `current_thread` Tokio runtime + `LocalSet` + `FifoScheduler`:** Each `Worker` owns an isolated single-threaded Tokio event loop whose OS thread is named `label` (visible in debuggers, profilers, and panic backtraces).
- **Drop-safe external cancellation:** Dropping the `Future` returned by `worker.run(effect)` sends an `interrupt_fork(None)` signal to the worker fiber—never aborting the worker thread—so uninterruptible regions and `Scope`/`ensuring` finalizers run to completion on the worker thread.
- **Non-blocking shutdown:** `worker.shutdown().await` is idempotent, stops admission, interrupts active fibers, and waits for their cleanup. External callers all await the same completed OS-thread join through `tokio::task::spawn_blocking`, including thread-local destruction. When called on that Worker's own OS thread, it requests shutdown and returns without self-joining, allowing the current fiber and its finalizers to finish. Dropping the last `Worker` clone requests shutdown without waiting.
- **Cross-runtime conformance parity:** With `FifoScheduler` and `Worker`, `core-effect-rs` executes the same multi-fiber turn-order scenarios as `core-effect-ts` (single-threaded JS job queue) and `core-effect-swift` (`FIFOExecutor` + `actor Worker`), enabling direct participation in `corescript/core-effect-conformance`.

---

### 8. Breaking-Change Inventory, Crate Coordination & Migration Plan

#### 8.1 Summary Migration Table

| Crate            | Breaking Change                                                                                                                                                                                                                                                     | Migration                                                                                                                                                                                                                               |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `effect_rt`      | Strip `Raw*` prefix from 19 types (`RawEffect` → `Effect`, etc.)                                                                                                                                                                                                    | Update imports to `effect_rt::{Effect, Cause, Exit, ...}` or `core_effect::rt::*`. (`RawAwaitInsideEffectGenDefect` unchanged.)                                                                                                         |
| `effect_rt`      | Rename 19 `*_unsafe` primitive methods & `add_finalizer_now`                                                                                                                                                                                                        | Replace with `*_sync` / `poll()` / `len_sync()` / `is_done()` / `is_shutdown()`.                                                                                                                                                        |
| `effect_rt`      | Rename `ForkOptions::with_uninterruptible`, `Cause::has_*`, `FiberRegistry::{size, has}`                                                                                                                                                                            | Replace with `with_interruptibility`, `has_failure`/`has_defect`/`has_interruption`/`is_interrupted_only`, `len`/`contains_key`.                                                                                                        |
| `effect_macros`  | Rename `#[environment]` → `#[layer]`                                                                                                                                                                                                                                | Replace `#[environment]` with `#[layer]`.                                                                                                                                                                                               |
| `effect_macros`  | Bare `#[effect_fn]` now emits `.with_span(concat!(module_path!(), "::", stringify!(fn)))`                                                                                                                                                                           | Behavioral change for bare `#[effect_fn]` (adds default span); explicit `"name"` unchanged; pass `#[effect_fn(no_span)]` to opt out.                                                                                                    |
| `effect_std`     | Rename 12 `*_unsafe` methods (`make_unsafe`, `offer_unsafe`, `fail_cause_unsafe`, `publish_unsafe`, `open_unsafe`, `close_unsafe`, `done_unsafe`, `end_unsafe`)                                                                                                     | Replace constructors with `::new(...)` and eager ops with `*_sync(...)`.                                                                                                                                                                |
| `effect_std`     | Rename `Context::make` / `ManagedRuntime::make` / `make_with_memo_map`                                                                                                                                                                                              | Replace with `Context::new`, `ManagedRuntime::new`, `ManagedRuntime::with_memo_map`.                                                                                                                                                    |
| `effect_std`     | Rename keyword-dodging & non-idiomatic methods (`await_`, `while_`, `find_error_option`, `get_option`, `get_reference`, `either`, `as_void`, `and_then`, `or_else(val)`, `fork_detach`, `as_scope`, `size`, `has`, `has_fails`/`has_dies`, `only_if_missing: bool`) | Replace with `wait`, `while_input`, `first_error`, `try_get`, `reference`, `result`, `discard`, `try_map`, `or` / `or_else(\|\| ...)`, `fork_detached`, `scope(&self)`, `len`, `contains_key`, `has_failure`/`has_defect`, `RunPolicy`. |
| `effect_std`     | Move combinators onto `Effectful` trait                                                                                                                                                                                                                             | Import `effect_std::prelude::*`, `core_effect::prelude::*`, or `effect_std::Effectful`.                                                                                                                                                 |
| `effect_std`     | Relax `Service` bounds to `?Sized` & tighten `Effect::async_callback` canceler env to `R`                                                                                                                                                                           | Update custom generic bounds mentioning `S: Service` if they want trait-object services (`S: Service + ?Sized`); fix any `async_callback` cancelers relying on mismatched `C`.                                                          |
| `effect_std`     | Add `#[must_use]` to `Effect`, `ScopedEffect`, `Layer`, `Schedule`, `Exit`, `Fiber`, `Enqueue`, `Dequeue`                                                                                                                                                           | Handle or explicitly discard unused effects/results.                                                                                                                                                                                    |
| `effect_testing` | Back `TestExecutor` with `FifoScheduler`; rename `TestClock::adjust` → `advance` and `TestClock::sleepers` → `pending_sleepers`                                                                                                                                     | Update call sites (`TestClock::advance`, `pending_sleepers`); fiber turn order in tests becomes strictly deterministic FIFO.                                                                                                            |
| `core_effect`    | Re-exports all breaking changes from `effect_rt`, `effect_macros`, `effect_std`, `effect_testing`                                                                                                                                                                   | Update `core_effect::prelude::*` consumers and `core_effect::rt::*` paths.                                                                                                                                                              |

#### 8.2 Coordination with Open PRs (#2 `effect_stream` and #3 `effect_schema`) and `consumer/tests/`

- **Ordering recommendation:** Land Proposal 0004 on `main` **before** merging PR #2 (`effect_stream`) and PR #3 (`effect_schema`)—or rebase PR #2 and PR #3 immediately after Proposal 0004 merges—so `effect_stream` and `effect_schema` build directly on unprefixed `effect_rt` types, `Effectful`, `#[service]` traits, `#[layer]`, `::new`/`*_sync`, and `FifoScheduler` without a second migration pass.
- **Specific touchpoints in PR #2 (`effect_stream`):** `Pull` / `Stream` / `Channel` / `Sink` use `effect_rt` (`Queue`, `PubSub`, `Scope`, `Effect`), `Queue::new` / `offer_sync` / `end_sync`, and `Effectful` combinators.
- **Specific touchpoints in PR #3 (`effect_schema`):** Effectful schema transformations return `Effect<T, SchemaError, R>` and should compose with `Effectful` and bare `#[effect_fn]` / `#[service]`.
- **`consumer/tests/`:** Update every affected file in [`consumer/tests/`](../consumer/tests/) (`effect_std.rs`, `facade.rs`, `layers.rs`, `macros.rs`, `observability.rs`, `primitives.rs`, `public_api.rs`, `supervision.rs`, `testing.rs`) in the same PR, adding new contract tests for trait-based `#[service]`, bare `#[effect_fn]`/`#[service]` auto-derived IDs, `#[layer]`, `Effectful` (including a custom downstream `Effectful` struct), unprefixed `core_effect::rt::*`, and `Worker`.
- **Change files:** Because every workspace crate is affected and visible through `core_effect`, create one `major` change file per crate (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, `core_effect`) via `workbench change-files create --package <crate>` during implementation (per `AGENTS.md`).

## Acceptance criteria

- [ ] **Zero `*_unsafe` APIs & Rust API Guidelines compliance:** Zero public `*_unsafe` methods remain in `effect_std` or `effect_rt`; synchronous constructors use `::new(...)`; eager ops use `*_sync` / `poll()`; `Deferred::wait`, `Latch::wait`, `Schedule::while_input`, `TestClock::advance`, `TestClock::pending_sleepers`, `Cause::first_error`, `Context::try_get`/`reference`, `Effect::result`/`discard`/`try_map`/`or`/`fork_detached`/`log_trace`, `CloseableScope::scope`, `len`/`is_empty`/`contains_key`, `RunPolicy`, `#[must_use]` on lazy/result types and `Enqueue`/`Dequeue`, `Effect::async_callback` canceler env fix, `Effect::timeout` `E: Clone` removal, and missing standard trait impls (`Error`, `source()`, `Default`, `Clone`/`Copy`, `From`) are all implemented and tested.
- [ ] **Auto-derived identifiers & `no_span` opt-out:** Unit and macro tests verify bare `#[effect_fn]` and `#[effect_fn(requires(...))]` attach `concat!(module_path!(), "::", stringify!(#ident))` spans (including on `ScopedEffect` through `Tracer`), `#[effect_fn(no_span)]` and `#[effect_fn(no_span, requires(...))]` omit the span while rejecting conflicting `#[effect_fn("name", no_span)]`, bare `#[service]` sets `const ID = concat!(module_path!(), "::", stringify!(#ident))`, explicit string overrides work on both, and rustdoc documents the `impl Foo` method limitation.
- [ ] **`#[layer]` rename & trait-based `#[service]`:** `#[environment]` is renamed to `#[layer]` across `effect_macros`, `effect_std`, `core_effect`, `guides/`, and `consumer/tests/`; `#[service]` works on `trait`, `struct`, and `enum` with positive and `trybuild` compile-fail tests verifying `dyn Trait` services (`Has<dyn CartStore>`, `yield_!(dyn CartStore)`, `into_layer()`, `CartStore::layer(...)`, `layer_effect`, `layer_scoped`, `#[layer]`, `merge_layers!`, `provide_service!`, `provide!`, unforgeable `ServiceWitness<dyn CartStore>`, and non-dyn-compatible trait rejection).
- [ ] **`Effectful` trait:** `Effect`, `ScopedEffect`, and a custom user `Effectful` type share the combinator suite via `Effectful` + `ScopeKind` + `CombineScope`; mixed `Effect`/`ScopedEffect` chains promote to `ScopedEffect`; compile-fail tests prove a `ScopedEffect` cannot be run with `Effect::run`, `ManagedRuntime::run`, `Worker::run`, or yielded inside non-scoped `effect!`; `Effectful` is re-exported in `effect_std::prelude` and `core_effect::prelude`.
- [ ] **Unprefixed `effect_rt` types:** All 19 type-erased `Raw*` types in `effect_rt` are renamed to unprefixed names (`effect_rt::Effect`, `core_effect::rt::Effect`, etc.), while `RawAwaitInsideEffectGenDefect` and `effect_std`'s `*_raw` boundary methods retain their names; `ScopedEffect::{as_raw, from_raw}` are added for boundary symmetry.
- [ ] **`FifoScheduler` & `Worker`:** `effect_rt::FifoScheduler`, `effect_rt::Worker`, and typed `effect_std::Worker` compile under `#![forbid(unsafe_code)]` on stable Tokio (`tokio = "1.38"`); dedicated tests verify strict FIFO turn ordering across multiple yielding/waking fibers, atomic quiescence notifications, graceful shutdown including detached-fiber finalizers, request-only self-shutdown from an uninterruptible worker effect, concurrent external callers waiting for the actual OS-thread join, drop-safe external cancellation, and `TestExecutor` FIFO determinism.
- [ ] **End-of-implementation Workbench preview (`examples/cart_demo.rs`):** A checked-in runnable example program under `crates/core_effect/examples/cart_demo.rs` (runnable via `cargo run -p core_effect --example cart_demo` or workspace `cargo run --example cart_demo`), depending **strictly** on the public `core_effect` facade (`use core_effect::prelude::*;`—no internal backdoors or direct `effect_rt` bypasses), demonstrates:
  1. Trait-based `#[service]` declarations (`CartStore`, `InventoryClient`) with concrete implementors + a value `#[service]` config struct, composed via `#[layer]` and `ManagedRuntime::new(...)` with observable LIFO release of `layer_scoped` resources on `dispose()`.
  2. Sequential authoring with bare `#[effect_fn]`, `effect!`, `scoped!`, and `yield_!(dyn ...)` exercising statically typed `Success`, `Failure`, and `Requirements` (including partial provision via `provide_service!` or `provide!`) plus a custom `Effectful` type using shared combinators.
  3. Structured concurrency (`Effect::all`, `Effect::race`, `fork_child`) alongside concurrency primitives (`Ref::new`, `Queue`, `Deferred::new` / `wait()`).
  4. Transient-failure retry and timeout handling with `Schedule`, plus structured interruption demonstrating uninterruptible `ensuring` / `on_interrupt` cleanup running to completion.
  5. Isolated deterministic FIFO execution via `Worker::new("cart-worker")?` → `worker.run(...)` → `worker.shutdown().await`.
  6. Clear, human-readable stdout showing happy path, retry recovery, cancellation cleanup, worker FIFO order, and graceful shutdown—paired with a companion `#[effect_test]` verifying the same domain effects deterministically under `TestClock`.
- [ ] **Workspace policy & full gate:** Update [`AGENTS.md`](../AGENTS.md) preview guidance to reference the Workbench preview runnable example requirement, update `guides/` and crate READMEs/doctests, update [`consumer/tests/`](../consumer/tests/), and pass `mise run check` (`test`, `doc` with `-D warnings`, `package`, `consumer` with and without `--features testing`, `publish:dry-run`, `hk check --all`, `validate`) with zero warnings on Linux, macOS, and Windows CI.

## Compatibility

Breaking across all five crates (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, `core_effect`), as itemized in [Section 8.1](#81-summary-migration-table). Because all crates are still at pre-release `0.0.0` and nothing has been published to crates.io yet, there are no published downstream crates to break—making this the ideal moment to land the alignment before `0.1.0`.

## Implications on adoption

- **Idiomatic Rust feel:** Removing `*_unsafe` and trailing-underscore keyword dodges, adding trait-based `#[service]`, and adopting `::new`/`*_sync`/`wait()` makes `core_effect` immediately familiar to Rust engineers coming from `std` and `tokio`.
- **Zero-duplication extensibility:** `Effectful` enables application-specific effect types and future crates (`effect_stream`, `effect_schema`, `effect_cli`, `effect_http`, `effect_sql`) to inherit the full combinator suite automatically and compose seamlessly with `Effect` and `ScopedEffect`.
- **Cross-language consistency:** Developers and agents moving between `core-effect-ts`, `core-effect-swift`, and `core-effect-rs` encounter aligned names (`#[layer]`/`@Layer`, bare `#[effect_fn]`/`@EffectFn`, `#[service]`/`@Service`, `Effectful`, `FifoScheduler`/`FIFOExecutor`, `Worker`, unprefixed runtime types) and deterministic FIFO turn ordering for shared conformance testing.
- **Reversibility:** Fully reversible prior to `0.1.0` publication.

## Scope

- Refactor `crates/effect_rt` (strip 19 `Raw*` prefixes, rename 19 `*_unsafe` methods and `add_finalizer_now`, API guidelines pass, implement `FifoScheduler` and `Worker`, fix `fork::spawn` eager pre-poll waker handling).
- Refactor `crates/effect_macros` (bare `#[effect_fn]` and `#[service]` auto-derived `<module_path>::<Name>`, `#[effect_fn(no_span)]` opt-out, rename `#[environment]` → `#[layer]` with `Clone`/`Copy` + `dyn Trait` support, extend `#[service]` to `trait` items, update `yield_!`/`merge_layers!`/`provide_service!`/`provide!` for `dyn Trait`).
- Refactor `crates/effect_std` (eliminate 12 `*_unsafe` methods, Rust API Guidelines pass, `?Sized` `Service`/`Has`/`Single`/`Context`/`Layer`, `ScopeKind`/`CombineScope`/`Effectful` trait, typed `Worker`, fix `async_callback`/`timeout`/`scoped_with_span`, `#[must_use]` & standard trait impls, prelude updates).
- Refactor `crates/effect_testing` (back `TestExecutor` with `FifoScheduler`, rename `TestClock::adjust` → `advance` and `sleepers` → `pending_sleepers`, add `TestLogger::layer`/`clear`, `TestExecutor::layer`, `TestRandom::feed_*_sync`).
- Update `crates/core_effect` (prelude & re-exports, add checked-in `examples/cart_demo.rs` Workbench preview).
- Update `consumer/tests/`, `guides/`, crate READMEs/doctests, `AGENTS.md` preview section, and Knope change files.

### Out of scope

- Implementing `effect_stream` (PR #2) or `effect_schema` (PR #3) — those remain separate proposals/PRs that coordinate with this alignment.
- Non-Tokio async runtimes (`smol`, `async-std`, `no_std`, WASM) — unchanged per [VISION.md](../VISION.md).
- Removing `core_effect` or renaming the five workspace crates — `core_effect` remains the single-dependency facade over `effect_rt`, `effect_std`, `effect_macros`, and `effect_testing`.
- Adopting `tokio_unstable` flags — `FifoScheduler` and `Worker` must stay 100% stable Rust and stable Tokio.

## Preview

- **Primary Workbench preview artifact:** Checked-in runnable example program `examples/cart_demo.rs` executed via `cargo run -p core_effect --example cart_demo`, exercising the full aligned public API strictly through `core_effect::prelude::*` (per `corescript/evolution/policies/workbench-preview.md`).
- **Secondary packaging & documentation previews:** `mise run doc` (`target/doc/core_effect/index.html`, `target/doc/effect_std/index.html`, `target/doc/effect_rt/index.html`) and `mise run consumer` verifying all five packaged `.crate` archives from outside with and without `--features testing`.

## Policies and decisions checked

- [`policies/README.md`](../policies/README.md) — checked; no active repo-local policies yet.
- `corescript/evolution/policies/workbench-preview.md` — checked; adopted directly as the `examples/cart_demo.rs` acceptance gate and `AGENTS.md` preview update.
- [`decisions/README.md`](../decisions/README.md) — checked; no active decisions yet.
- [`VISION.md`](../VISION.md) — checked; strengthens _Project the semantics, write idiomatic Rust_, _Separate the engine from the surface_, and _Make invalid programs uncompilable_.
- [`AGENTS.md`](../AGENTS.md) — checked; preserves `#![forbid(unsafe_code)]`, `consumer/tests/` external verification, MIT licensing, per-crate change files, and `mise run check`.

## Future directions

- **Cross-runtime conformance harness (`corescript/core-effect-conformance`):** Plug `Worker` + `FifoScheduler` + `TestClock` into the shared conformance runner alongside `core-effect-ts` and `core-effect-swift` to verify turn-by-turn semantic parity.
- **Rebase `effect_stream` (PR #2) and `effect_schema` (PR #3):** Align both crates with unprefixed `effect_rt`, `Effectful`, `#[service]` traits, and `#[layer]` before `0.1.0`.
- **Optional `ManagedRuntime::on_worker` / `Worker::layer`:** Allow a `ManagedRuntime` to bind all fiber execution to a dedicated `Worker`'s `FifoScheduler` via a single constructor or layer.

## Alternatives considered

- **Companion marker struct (`CartStoreService`) for trait-based `#[service]` (Swift `CS-0001` shape):** Generating a sibling `pub struct CartStoreService;` with `impl Service for CartStoreService { type Target = dyn CartStore; }` would avoid `?Sized` bounds on `Service`, but forces every signature and macro call to reference a synthetic name the user never wrote (`Has<CartStoreService>`, `yield_!(CartStoreService)`, `#[layer] struct AppLayer(CartStoreService)`). Relaxing `Service` to `?Sized` and implementing `Service for dyn CartStore` uses Rust's native `dyn Trait` type everywhere with zero synthetic type names.
- **Separate `EffectfulUnscoped` / `EffectfulScoped` traits instead of GAT `ScopeKind`:** Splitting into two traits duplicates the entire 40-method combinator surface and cannot express mixed `Effect` + `ScopedEffect` composition (`CombineScope`) cleanly. Rust 2024 GATs make a single `Effectful` trait concise and type-safe.
- **Keeping combinators as inherent methods on `Effect` and `ScopedEffect` in addition to `Effectful`:** Avoids importing `Effectful` when not using the prelude, but duplicates ~40 method signatures three times (`Effect`, `ScopedEffect`, `Effectful`) and risks drift. Placing combinators once on `Effectful` and re-exporting `Effectful` in `prelude` matches Rust's `Iterator`, `FutureExt`, `Enqueue`, and `Dequeue` conventions.
- **Using `tokio::runtime::Builder::disable_lifo_slot()` instead of `FifoScheduler`:** Requires `#[cfg(tokio_unstable)]`, which breaks downstream builds without custom `RUSTFLAGS` and cannot be depended on by crates.io packages. An explicit `VecDeque`-backed `FifoScheduler` with `std::task::Wake` works on 100% stable Tokio with zero `unsafe`.
- **Renaming the `effect_rt` crate to `core_effect` (mirroring Swift's `CoreEffect` / `Effect` module split):** Rejected because `core_effect` is already established in Proposal 0001 and `VISION.md` as the single-dependency facade crate (mirroring Bevy/Futures) over `effect_rt`, `effect_std`, `effect_macros`, and `effect_testing`. Stripping `Raw*` prefixes inside `effect_rt` gives the exact same unprefixed ergonomics (`effect_rt::Effect` / `core_effect::rt::Effect`) without churning crate names.

## Open questions

None.
