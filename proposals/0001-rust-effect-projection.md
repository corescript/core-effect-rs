---
id: proposal.0001
title: Rust-First Effect Projection
authors: [Mark Malstrom]
status: implemented
pull-request: https://github.com/corescript/core-effect-rs/pull/1
issues: []
supersedes: []
---

# Rust-First Effect Projection

## Summary

Design the initial Effect 4 core projection for Rust across five independently versioned crates (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, and the `core_effect` facade crate with `prelude`), pairing a type-erased Tokio-first runtime with a safe typed `Effect<A, E, R>` API, authoring macros, and virtual-time testing pinned to `effect@4.1.7`.

## Motivation

Rust applications, CLIs, and libraries—including the `agent-cli` and `cargo-package` project templates—currently rely on ad-hoc combinations of `Result`, `tokio::spawn`, `JoinHandle::abort`, manual dependency injection, and wall-clock sleeps. This creates four recurring failure modes:

1. **Broken resource cleanup on cancellation.** Dropping a Tokio future or calling `JoinHandle::abort()` terminates a task at its last `.await` point without running async cleanup, leaving sockets unflushed, temporary files behind, or child tasks orphaned.
2. **Untracked ambient dependencies and global singletons.** Services, clocks, loggers, and configuration are either passed manually through every call signature or hidden behind global statics that resist isolation in tests.
3. **Flaky, slow time-dependent tests.** Retries, backoff schedules, timeouts, and concurrent races either wait on real wall-clock timers or rely on Tokio's global `time::pause()`, which cannot isolate virtual time per test runtime or guarantee fiber quiescence between scheduled ticks.
4. **Architectural drift across languages.** Companion Effect 4 projections are being built for TypeScript (`corescript/core-effect-ts`) and Swift (`corescript/core-effect-swift`), and the Effect template migration (`agentic-projects` PR #4) marks `agent-cli` and `cargo-package` as blocked on an `effect-rust` capability. Without a Rust projection sharing Effect 4's semantics, Rust products cannot adopt the same service, layer, scope, failure, and testing architecture.

## Domain grounding

### Established context

- **Pinned upstream specification:** `effect@4.1.7` (commit `ddc5b589c6cb1e77b9e0ea6deaf8b9279b2d7050` in `Effect-TS/effect`) defines the Effect 4 behavioral oracle: flattened `Cause` (flat list of `Fail` / `Die` / `Interrupt` reasons), unified `Context` (`Service` + `Reference` replacing v3's `Tag` + `FiberRef`), unified `Layer` (built-in scoped acquisition and shared `MemoMap` across nested `provide`), unified `Queue` (absorbing `Mailbox`, terminating via `Done` or typed failure), streamlined relative-duration `Schedule`, and `TestClock`.
- **Companion projections:** `corescript/core-effect-swift` (CS-0001) and `corescript/core-effect-ts` (CS-0002) each separate a low-level runtime layer from a high-level human-authored layer over one shared engine. CoreScript is not planned to target Rust, so this repository governs its own proposals independently while retaining the same two-layer separation (mirroring Rust's own `core`/`std` boundary between low-level internals and safe ergonomic wrappers).
- **crates.io namespace audit (2026-11-30):** `effect-runtime` is already published on crates.io (`v0.1.0` by an unrelated project). `core_effect`, `effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, `effect_schema`, and `effect_stream` are all available on crates.io.
- **Rust 2024 / Tokio realities:**
  - Rust supports default generic type parameters on structs (`struct Effect<A, E = Infallible, R = NoRequirements>`), making common pure and IO signatures concise without extra type aliases.
  - Rust trait objects cannot combine multiple non-auto traits (`dyn ProvidesA + ProvidesB` is illegal), so Swift's existential protocol composition does not translate literally; instead, polymorphic trait bounds (`R: Has<A> + Has<B>`) give commutativity, idempotence, and subset widening natively in `rustc`.
  - Rust's `async` blocks compile into compiler-generated stackless state machines (`Future`) whose `poll()` method can be driven synchronously in a tight trampoline loop without yielding to Tokio's scheduler on pure steps.
  - `tokio::task_local!` provides per-task ambient storage analogous to Swift's `@TaskLocal`, while Tokio `JoinHandle::abort()` drops futures immediately without running async finalizers—making a dedicated cooperative `InterruptSignal` mandatory.
  - **Facade crate + `prelude` convention:** In Rust, an umbrella distribution crate that re-exports independently versioned sub-crates behind additive Cargo features (like `bevy` over `bevy_*`, `futures` over `futures-*`, or the Remix/Pitlane umbrella model) is called a **facade crate**, while a **`prelude` module** (`core_effect::prelude::*` / `effect_std::prelude::*`) inside a crate re-exports the core types, traits, and macros for one-line imports.

### Relevant constraints and principles

- [VISION.md](../VISION.md) defines the project's goals, minimum viable product, and five design principles: _Project the semantics, write idiomatic Rust_; _Separate the engine from the surface_; _Make invalid programs uncompilable_; _Tokio-first, never Tokio-leaking_; and _Narrow, composable `effect_*` crates_.
- [AGENTS.md](../AGENTS.md) requires `effect_std`, `effect_macros`, `effect_testing`, and `core_effect` to remain `#![forbid(unsafe_code)]`, every crate to pass `mise run check` (`test`, `doc` with `-D warnings`, `package`, `consumer`, `publish:dry-run`, `hk check --all`, `validate`), and every public API change to be verified from outside through [`consumer/`](../consumer/Cargo.toml).
- Toolchain floor: Rust `1.100.0`, edition `2024`, pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) and [`Cargo.toml`](../Cargo.toml).

### Quality bar

- Every Effect 4.1.7 core semantic—flattened `Cause` recovery rules (`Fail + Die` bypassing typed `catch`), `uninterruptibleMask` restoring the enclosing interruptibility status, LIFO `Scope` finalizers running even when registered on an already-closed scope, `MemoMap` layer deduplication across diamonds and nested `provide`, interruptible `Queue`/`Deferred`/`Semaphore` suspension without item loss, and deterministic chronological `TestClock` wake-ups—must match upstream `effect@4.1.7` unless explicitly recorded in the [Deviation Ledger](#deviation-ledger-rust-vs-effect-417-typescript).
- Compile-time requirement checking must be verified with both positive tests and negative compile-fail tests (`trybuild`).
- Zero warnings under `cargo clippy --workspace --locked --all-targets -- -D warnings` and `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --no-deps`.

### Remaining uncertainty

None.

## Existing baseline

This repository is freshly bootstrapped from the `cargo-package` template as a four-crate Cargo workspace (`crates/effect_rt`, `crates/effect_macros`, `crates/effect_std`, `crates/effect_testing`) with lockstep placeholder `0.0.0` stubs and a passing [`consumer/`](../consumer/tests/public_api.rs) test harness. No Effect types or runtime primitives exist yet in Rust.

The closest design baseline is the Swift-first Effect projection (`CS-0001` in `corescript/evolution/proposals/0001-swift-effect-projection.md`). We preserve its two-layer zero-duplication architecture, full 3-channel static type checking (`Success`, `Failure`, `Requirements`), unforgeable `ServiceWitness<S>` capability pattern, orthogonal `ScopedEffect`, Tokio/structured-concurrency execution model, complete 14-module Effect 4.1.7 surface, and deterministic `TestClock`/`TestExecutor` design—while adapting every surface construct to Rust's ownership model, trait system, `Future::poll` state machines, `tokio::task_local!`, proc macros, and Rust's facade-crate + per-crate versioning ecosystem pattern.

## Proposed solution

Implement the full Effect 4.1.7 core foundation across four focused, independently versioned `effect_*` crates (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`) plus a `core_effect` umbrella/facade crate (mirroring Remix/Pitlane/Bevy) so applications can depend on a single crate and import `core_effect::prelude::*`, while narrow libraries can still depend directly on individual `effect_*` crates. Handwritten Rust preserves **all three channels**—`Success`, `Failure`, and `Requirements`—checked statically by `rustc`:

```rust
use core_effect::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cart {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoadCartError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("cart not found: {id}")]
    NotFound { id: String },
}

#[service("shop/CartStore")]
#[derive(Clone)]
pub struct CartStore {
    pub find: Arc<dyn Fn(&str) -> Effect<Option<Cart>, StoreError> + Send + Sync>,
}

#[effect_fn("loadCart")]
pub fn load_cart<R: Has<CartStore> + Has<Logger>>(
    id: String,
) -> Effect<Cart, LoadCartError, R> {
    let store = yield_!(CartStore);
    yield_!(Logger::info(format!("loading {id}")));
    let cart = yield_!((store.find)(&id).map_err(LoadCartError::Store));
    cart.ok_or(LoadCartError::NotFound { id })
}
```

Attempting to run `load_cart("42".into())` without providing `CartStore` and `Logger` **fails at compile time**:

```text
Effect::run(load_cart("42".into()))
  → compile error: `NoRequirements: Has<CartStore>` is not satisfied

#[environment]
pub struct AppEnv(CartStore, Logger);

let app_layer = AppEnv::layer(CartStore::live_layer(), Logger::live_layer());
let runtime = ManagedRuntime::make(app_layer);
let cart = runtime.run(load_cart("42".into())).await?;
  → compiles cleanly, runs on Tokio with task-local fiber state, disposes scopes in LIFO order
```

## Detailed design

This proposal updates the workspace layout and replaces the placeholder stubs in:

- [`crates/effect_rt/src/lib.rs`](../crates/effect_rt/src/lib.rs) and [`crates/effect_rt/Cargo.toml`](../crates/effect_rt/Cargo.toml)
- [`crates/effect_macros/src/lib.rs`](../crates/effect_macros/src/lib.rs) and [`crates/effect_macros/Cargo.toml`](../crates/effect_macros/Cargo.toml)
- [`crates/effect_std/src/lib.rs`](../crates/effect_std/src/lib.rs) and [`crates/effect_std/Cargo.toml`](../crates/effect_std/Cargo.toml)
- [`crates/effect_testing/src/lib.rs`](../crates/effect_testing/src/lib.rs) and [`crates/effect_testing/Cargo.toml`](../crates/effect_testing/Cargo.toml)
- New crate `crates/core_effect/` (`Cargo.toml`, `README.md`, `src/lib.rs`) — the umbrella/facade crate
- [`Cargo.toml`](../Cargo.toml) (add `crates/core_effect` member, move to per-crate versions instead of `[workspace.package].version`, add workspace dependencies: `tokio`, `syn`, `quote`, `proc-macro2`, cron parser, and `trybuild` as dev-dependency)
- [`knope.toml`](../knope.toml) (switch from single `[package]` to per-crate `[packages.<name>]` with `<crate>/v<version>` tags)
- [`mise.toml`](../mise.toml), [`AGENTS.md`](../AGENTS.md), [`README.md`](../README.md), and [`.agents/commit-scopes`](../.agents/commit-scopes) (add `core_effect` facade crate and per-crate release commands/scopes)
- [`consumer/Cargo.toml`](../consumer/Cargo.toml) and [`consumer/tests/public_api.rs`](../consumer/tests/public_api.rs) (verify all five packaged `.crate` archives, including consuming via `core_effect::prelude::*` and via direct `effect_*` crates)

### 1. Crate & Module Architecture

```text
                        ┌─────────────────────┐
                        │     core_effect     │  (Umbrella / facade crate + `prelude`)
                        └──┬──────┬───────┬───┘
                           │      │       │ (optional `testing` feature)
            ┌──────────────┘      ▼       └──────────────┐
            │           ┌─────────────────────┐          │
            │           │    effect_macros    │          │
            │           └─────────┬───────────┘          │
            ▼                     ▼ (re-exported)        ▼
┌───────────────────┐   ┌─────────────────────┐   ┌───────────────────┐
│     effect_rt     │◄──┤     effect_std      │◄──┤  effect_testing   │
└───────────────────┘   └─────────────────────┘   └───────────────────┘
            ▲                                            │
            └────────────────────────────────────────────┘
```

| Crate            | Safety Policy                                                                                                                         | Audience                                                                  | Responsibility                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `effect_rt`      | `unsafe_code = "warn"`, `undocumented_unsafe_blocks = "warn"` (prefer safe Rust; any justified `unsafe` documented with `// SAFETY:`) | `effect_std`, `effect_testing`, future `effect_*` crates, low-level hosts | Erased `RawEffect`, `RawCause`, `RawReason`, `RawExit`, `RawFiber`, `RawScope`, `RawContext`, `RawLayer`, `MemoMap`, `Defect`, Tokio-first trampoline and scheduler, `CURRENT_FIBER` `tokio::task_local!`, cooperative `InterruptSignal`, supervision registry, and `RawGenerator` polling hook.                                                                                                                                                                                                                                                                                     |
| `effect_macros`  | `#![forbid(unsafe_code)]`                                                                                                             | Re-exported by `effect_std` and `core_effect`                             | Implements `#[effect_fn]`, `effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `#[service]`, `#[environment]`, `merge_layers!`, `provide_service!`, `provide!`, and `#[effect_test]`.                                                                                                                                                                                                                                                                                                                                                                                                 |
| `effect_std`     | `#![forbid(unsafe_code)]`                                                                                                             | Narrow Rust libraries or direct consumers                                 | Strongly typed `Effect<A, E, R>`, `ScopedEffect<A, E, R>`, `Cause<E>`, `Exit<A, E>`, `Done<A>`, `Fiber<A, E>`, `SharedFiber<A, E>`, `InterruptHandle`, `Scope`, `CloseableScope`, `Context<R>`, `Service`, `ServiceWitness<S>`, `Has<S>`, `Reference`, `References`, `Layer<Out, E, In>`, `ManagedRuntime<Out, LayerE>`, `Schedule<Out, In, E, R>`, concurrency primitives (`Ref`, `SynchronizedRef`, `Deferred`, `Queue`, `PubSub`, `Semaphore`, `PartitionedSemaphore`, `Latch`, `FiberSet`, `FiberMap`, `FiberHandle`), `prelude`, and Tokio interop. Re-exports `effect_macros`. |
| `effect_testing` | `#![forbid(unsafe_code)]`                                                                                                             | Unit & integration tests (`dev-dependencies`)                             | `TestExecutor` (deterministic single-threaded Tokio `LocalSet` quiescence driver), `TestClock`, `TestRandom`, `TestLogger`, `run_effect_test`, and `#[effect_test]`.                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `core_effect`    | `#![forbid(unsafe_code)]`                                                                                                             | Default single-dependency entry point for Rust apps, CLIs, and templates  | Umbrella/facade crate re-exporting `effect_std` (at crate root and `core_effect::std`), `effect_rt` (`core_effect::rt`), `effect_macros` (`core_effect::macros`), `core_effect::prelude`, and optional additive features (`testing` → `core_effect::testing`, and future `schema`, `stream`, `cli`, `http`, `sql`).                                                                                                                                                                                                                                                                  |

#### Per-Crate Versioning & Facade Distribution (`knope.toml`)

Each crate in `crates/` carries its own `version` field in its `Cargo.toml` and its own `[packages.<name>]` section in [`knope.toml`](../knope.toml):

- **Independent semver & tags:** Knope releases each changed crate independently using `<crate>/v<version>` tags (`effect_rt/v0.1.0`, `effect_macros/v0.1.0`, `effect_std/v0.1.0`, `effect_testing/v0.1.0`, `core_effect/v0.1.0`). [`.github/workflows/prepare-release.yml`](../.github/workflows/prepare-release.yml) already supports `[packages.<name>]` and raises each newly released crate to `RELEASE_VERSION` (`0.1.0`) independently.
- **Versioned files per package:** Each `[packages.<name>]` entry updates its own `crates/<name>/Cargo.toml`, its `Cargo.lock` dependency entry, its `[workspace.dependencies]` constraint in root [`Cargo.toml`](../Cargo.toml) (when depended on by sibling crates), and its specific unpacked path in [`consumer/Cargo.toml`](../consumer/Cargo.toml) (`target/crate/package/<name>-(?<version>[^"]+)`).
- **Authoring change files:** Pull requests use `workbench change-files create --package <name>` for each affected crate.
- **Umbrella / facade ergonomics:** `core_effect` depends on compatible semver ranges of `effect_rt`, `effect_macros`, `effect_std`, and (behind the optional `testing` feature, off by default) `effect_testing`. Applications and templates can add a single dependency (`core_effect`) and `use core_effect::prelude::*;` without tracking individual sub-crate versions, while libraries that want a minimal dependency graph can depend directly on `effect_std` or `effect_rt`.
- **Publishing:** `mise run publish` publishes only crates whose current workspace version is not yet on crates.io in topological dependency order (`effect_rt`, `effect_macros` → `effect_std` → `effect_testing` → `core_effect`), avoiding failures on unchanged crates during a partial workspace release.

#### Two-Layer Contract & Zero Duplication

Every runtime semantic—fiber lifecycle, interruption masks, `Scope` LIFO finalizers, `Context` inheritance, `Layer` `MemoMap` sharing, `Clock` sleep scheduling, `Queue` backpressure, `Deferred` completion, `PubSub` fan-out—lives **once** in `effect_rt`.

`effect_std` is a zero-duplication, type-safe projection over `effect_rt`:

- `Effect<A, E, R>` wraps `RawEffect` plus `PhantomData<fn(&R) -> Result<A, E>>` (zero runtime overhead for `A`, `E`, `R`).
- `ScopedEffect<A, E, R>` wraps `RawEffect` plus `PhantomData<fn(&R) -> Result<A, E>>`.
- `Cause<E>` projects `RawCause` with typed `Reason::Fail(E)` extraction.
- `Exit<A, E>` projects `RawExit`.
- `Fiber<A, E>` and `SharedFiber<A, E>` wrap `Arc<RawFiber>`.
- `Layer<Out, E, In>` wraps `RawLayer` (`Out`, `E`, `In` are compile-time phantom parameters with zero runtime storage cost).

#### Boundary Interop Between Layers

Typed `effect_std` values and erased `effect_rt` values compose explicitly:

```rust
// Typed `effect_std` -> Erased `effect_rt`
let raw: RawEffect = typed_effect.into_raw();

// Erased `effect_rt` -> Typed `effect_std` (explicit runtime type check at the boundary)
let typed: Effect<Cart, LoadCartError, NoRequirements> =
    Effect::from_raw(raw);
```

If a `RawEffect` produces a success or failure value whose dynamic `TypeId` does not match the asserted Rust type at `Effect::from_raw`, the mismatch becomes a **`Cause::die` defect** (`TypeMismatchDefect { expected, actual }`)—never undefined behavior and never a silently swallowed error.

---

### 2. Execution Model on Tokio & `tokio::task_local!`

#### 1. Lazy Values + Stack-Safe Synchronous Trampoline Inside a Tokio Task

`Effect` values are lazy, immutable, `Clone + Send + Sync` descriptions (`Arc<RawEffectNode>`). Executing an effect runs a single `RawFiber` inside a Tokio task:

- **Pure / synchronous steps** (`succeed`, `fail`, `die`, `sync`, `suspend`, `map`, `flat_map`, `fold_cause`, `context`, `provide_context`, `ensuring`, and synchronous steps inside `Effect::gen`) execute in an iterative heap-stack trampoline (`Vec<Continuation>`) with **zero Tokio `.await` suspension** and **zero call-stack growth**.
- **Cooperative yielding:** After `References::MaxOpsBeforeYield` (default `2048`) pure operations, the trampoline calls `scheduler.yield_now().await` (`tokio::task::yield_now().await` in live mode, or a controlled turn yield in `TestExecutor`), keeping CPU-heavy loops interruptible and fair.
- **Async boundaries** (`from_future`, `async_callback`, `Clock::sleep`, `Deferred::await_`, `Queue::take`, `Fiber::join`) suspend the Tokio task once and resume the trampoline upon completion.

#### 2. Fiber State & `tokio::task_local!` Propagation

```rust
tokio::task_local! {
    pub(crate) static CURRENT_FIBER: Arc<RawFiber>;
}
```

- Every root fiber (`Effect::run*`, `ManagedRuntime::run*`) and every forked fiber (`fork_child`, `fork_scoped`, `fork_in`, `fork_detach`) executes inside `CURRENT_FIBER.scope(Arc::clone(&fiber), fiber.run_loop())`.
- `RawFiber` owns:
  - `id: FiberId` (monotonic `u64`),
  - `context: RwLock<RawContext>` (fast read/snapshot of ambient services, references, log annotations, and spans),
  - `interruptibility: AtomicUsize` (depth counter; `0` = interruptible, `> 0` = uninterruptible),
  - `interrupt: InterruptSignal` (`AtomicBool` + `tokio::sync::Notify` + `Mutex<Vec<Option<FiberId>>>`),
  - `children: Mutex<HashMap<FiberId, Arc<RawFiber>>>` (supervised child registry),
  - `completion: CompletionCell` (waiter `Notify` + `OnceLock<RawExit>` / take-once value slot).
- Any Rust code running inside a fiber (including `Effect::from_future`, `Logger`, `Clock`, and `Effect::gen` yield slots) reads the active fiber via `CURRENT_FIBER.try_with(...)` without threading context through intermediate Tokio futures.
- Forked fibers snapshot `parent.context_snapshot()` (`Arc` copy-on-write clone) before entering their own `CURRENT_FIBER.scope(child, ...)`, ensuring `locally` / `provide_context` modifications are lexically scoped and never mutate parent or sibling fibers.
- `RawFiber` exposes a read-only `current_fiber_id() -> Option<FiberId>` helper so Rust `tracing` layers or diagnostics can correlate logs with Effect fiber IDs.

#### 3. Cooperative Interruption vs. Tokio Task Drop / `JoinHandle::abort()`

Tokio's `JoinHandle::abort()` and future dropping tear down a task immediately at its last `.await` without running async cleanup. `effect_rt` therefore decouples Effect interruption from Tokio task abortion:

1. **Dedicated `InterruptSignal`:** Calling `fiber.interrupt()` or `fiber.interrupt_fork()` sets `fiber.interrupt.requested` and notifies `fiber.interrupt.notify`—it **never** calls `JoinHandle::abort()`.
2. **Interruptible vs. uninterruptible regions:**
   - Before each trampoline step and around every interruptible async wait, the fiber checks `should_interrupt()` (`requested && interruptibility == 0`).
   - Interruptible async waits race the operation future against `fiber.interrupt.notified()` via `tokio::select! { biased; _ = fiber.interrupt.notified() => ..., res = op => ... }`.
   - Inside `uninterruptible`, `uninterruptible_mask`, `ensuring`, and `Scope::close`, `interruptibility > 0`, so the wait does **not** race against `interrupt.notified()` and async finalizers (flushing sockets, closing files/connections, releasing locks) run to completion.
3. **External Tokio cancellation bridge (e.g., `tokio::select!` dropping `runtime.run(effect)`):**
   - `runtime.run(effect)` spawns the root fiber as an independent Tokio task and returns a `RunFuture` carrying a `Drop` guard.
   - If the caller drops `RunFuture` before the fiber finishes (e.g., another `tokio::select!` branch wins or a Hyper/Axum request disconnects), the `Drop` guard calls `fiber.interrupt_fork(None)` (recording `Reason::Interrupt { fiber_id: None }`). Because the fiber lives on its own Tokio task, it honors all uninterruptible regions, interrupts its supervised children, and runs every `Scope` and `ensuring` finalizer in LIFO order instead of leaking resources.
   - Callers who need to await full finalizer completion on shutdown use `runtime.run_fork(effect)` followed by `fiber.interrupt().await`.
4. **Effect 4 `uninterruptible_mask` & `disconnect`:**
   - `Effect::uninterruptible_mask(|restore| ...)` enters an uninterruptible region and passes a `Restore` token that restores the _enclosing_ interruptibility status (staying uninterruptible if already inside an outer uninterruptible region, matching Effect 4).
   - `Effect::disconnect(effect)` runs `effect` in a detached fiber so interrupting the caller returns immediately with `Cause::interrupt` while the disconnected effect completes in the background.

#### 4. Structured Supervision & Concurrent Combinators

- **`Effect::fork_child`:** Spawns a supervised Tokio task (on the current `Scheduler`, inheriting `RawContext`), registers it in `parent.children`, and removes it on exit. When the parent fiber exits, its exit phase enters uninterruptible mode, interrupts all remaining children, and awaits their completion before completing the parent.
- **`Effect::fork_scoped` / `Effect::fork_in(scope)`:** Registers a finalizer on the target `Scope` that interrupts and awaits the child fiber when the scope closes.
- **`Effect::fork_detach`:** Spawns an unsupervised daemon fiber inheriting the `RawContext` snapshot.
- **Effect 4 `ForkOptions`:** All `fork_*` variants accept `ForkOptions { start_immediately: bool, uninterruptible: ForkInterruptibility }` (`Inherit`, `Interruptible`, `Uninterruptible`).
- **`Effect::all`, `Effect::for_each`, `Effect::race`:**
  - `Concurrency::Sequential` (default `1`): executes sequentially on the current fiber without spawning Tokio tasks.
  - `Concurrency::Unbounded` / `Concurrency::Bounded(n)` / `Concurrency::Inherit` (reads `References::CurrentConcurrency`): spawns child fibers concurrently with semaphore slot throttling for `Bounded(n)`, preserves input order for results, and immediately interrupts remaining siblings on first failure (`all`/`for_each`) or first winner (`race`).

#### 5. Schedulers & Execution Modes

Scheduling is controlled through `References::Scheduler`:

| Mode                                | Backing Tokio Primitive                                                                                 | Use Case                                                                                                                                                                                       |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Tokio Live (default)**            | `tokio::spawn` + `tokio::time::sleep` on the ambient Tokio runtime (multi-threaded or `current_thread`) | Native Rust CLIs, servers, and libraries running under `#[tokio::main]` or an explicit `tokio::runtime::Runtime`.                                                                              |
| **Tokio Local (`LocalSet`)**        | `tokio::task::spawn_local` inside a `LocalSet`                                                          | Single-threaded deterministic workloads or local-task integrations.                                                                                                                            |
| **TestExecutor** (`effect_testing`) | Dedicated single-threaded `current_thread` Tokio runtime + `LocalSet` + quiescence tracker              | Deterministic virtual-time testing with `TestClock`; drains all active fibers until every live fiber is completed or parked on a `TestClock`/concurrency waiter before advancing virtual time. |

---

### 3. Low-Level Runtime Layer (`effect_rt`)

`effect_rt` provides the type-erased execution engine consumed by `effect_std`, `effect_testing`, and future `effect_*` crates.

#### Core Erased Types

```rust
/// Monotonic identifier assigned to every fiber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FiberId(pub u64);

/// Unexpected defect (panic, type mismatch at raw boundary, or explicit `Effect::die`).
#[derive(Debug, Clone)]
pub struct Defect {
    message: Arc<str>,
    payload: Option<Arc<dyn Any + Send + Sync>>,
    location: Option<&'static std::panic::Location<'static>>,
}

/// Flattened Effect 4 cause reason (erased).
pub enum RawReason {
    Fail(Arc<dyn Any + Send + Sync>),
    Die(Defect),
    Interrupt { fiber_id: Option<FiberId> },
}

pub struct RawCause {
    pub reasons: Vec<RawReason>,
    pub annotations: RawCauseAnnotations,
}

pub enum RawExit {
    Success(RawValue),
    Failure(RawCause),
}
```

- **`RawValue`:** Supports both owned single-take values (`Box<dyn Any + Send>`) for non-`Clone` Rust resources (`File`, `TcpStream`) and shared values (`Arc<dyn Any + Send + Sync>`) for services and `SharedFiber` results.
- **`RawEffect`:** Opaque `Clone + Send + Sync` struct wrapping `Arc<RawEffectNode>` covering all primitive instructions (`Succeed`, `Fail`, `Die`, `Sync`, `Suspend`, `FlatMap`, `FoldCause`, `Async`, `FromFuture`, `Gen`, `Context`, `ProvideContext`, `Interruptibility`, `Fork`, `Ensuring`, `YieldNow`, `WithSpan`, `Disconnect`).
- **`RawContext`:** Persistent copy-on-write service/reference map (`Arc<HashMap<Cow<'static, str>, Arc<dyn Any + Send + Sync>>>`) keyed by stable string IDs (`"shop/CartStore"`, `"effect/Clock"`), paired with direct `Arc`-cached slots for hot built-in references (`Clock`, `Scheduler`, `Random`, `Logger`, `MinimumLogLevel`, `CurrentConcurrency`, `MaxOpsBeforeYield`, `CurrentMemoMap`, `Tracer`).
- **`RawScope`:** `Mutex`-protected LIFO finalizer registry supporting `add_finalizer`, `close(exit, strategy)`, and `fork(strategy)`. Adding a finalizer to an already-closed scope executes it immediately with the closing `RawExit`.
- **`RawLayer` & `MemoMap`:** Layer build DAG with monotonic `LayerId` memoization, shared across nested `provide` calls by default unless `local: true` or `RawLayer::fresh` is used.
- **`RawGenDriver` (Synchronous `Future::poll` Trampoline Hook):** Drives a `Pin<Box<dyn Future<Output = RawExit> + Send>>` directly inside the fiber trampoline loop. When the polled future stashes a yielded `RawEffect` into the fiber's yield slot and returns `Poll::Pending`, the trampoline immediately evaluates that `RawEffect` (synchronously if pure, or on Tokio if async), places its outcome into the resume slot, and resumes polling—catching any accidental raw non-Effect `.await` (empty yield slot on `Poll::Pending`) as a `RawAwaitInsideEffectGenDefect`.

---

### 4. High-Level Typed Rust API (`effect_std`)

#### Representing `Effect<A, E, R>` and Static Requirements (`R`)

```rust
/// Marker environment providing no services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NoRequirements(());

/// Lazy description of an effectful computation.
///
/// - `A`: success value (`Send + 'static` when executed)
/// - `E`: typed domain failure (defaults to `std::convert::Infallible`)
/// - `R`: required environment capability (defaults to `NoRequirements`, contravariant)
pub struct Effect<A, E = Infallible, R = NoRequirements> {
    raw: RawEffect,
    _marker: PhantomData<fn(&R) -> Result<A, E>>,
}

/// Effect that additionally requires a [`Scope`] to acquire managed resources.
/// Orthogonal to `R`, so [`Effect::scoped`] eliminates `Scope` while preserving all `R`.
pub struct ScopedEffect<A, E = Infallible, R = NoRequirements> {
    raw: RawEffect,
    _marker: PhantomData<fn(&R) -> Result<A, E>>,
}
```

#### How `Requirements` Works Statically: `Has<S>` + Unforgeable `ServiceWitness<S>`

| Concept                | Effect 4 (TypeScript)  | Swift (`CS-0001`)                        | Rust (`effect_std`)                                               |
| ---------------------- | ---------------------- | ---------------------------------------- | ----------------------------------------------------------------- |
| No requirements        | `never`                | `NoRequirements` (`Any`)                 | `NoRequirements`                                                  |
| Single service         | `CartStore`            | `any ProvidesCartStore`                  | `R: Has<CartStore>` (concrete `Single<CartStore>`)                |
| Multiple services      | `CartStore \| Logger`  | `any ProvidesCartStore & ProvidesLogger` | `R: Has<CartStore> + Has<Logger>` (concrete `#[environment]`)     |
| Commutativity          | `A \| B == B \| A`     | `any A & B == any B & A`                 | `Has<A> + Has<B>` == `Has<B> + Has<A>` (native in `rustc`)        |
| Idempotence            | `A \| A == A`          | `any A & A == any A`                     | `Has<A> + Has<A>` == `Has<A>` (native in `rustc`)                 |
| Subsumption / widening | `never <: A <: A \| B` | `any A & B <: any A <: Any`              | Polymorphic `R` unifies automatically — **zero `.widen()` calls** |

Every service capability is backed by a **mathematically unforgeable `ServiceWitness<S>`**:

```rust
pub trait Service: Send + Sync + 'static {
    /// Stable service identifier (e.g., `"shop/CartStore"`).
    const ID: &'static str;
}

/// Zero-sized proof token constructible ONLY inside `effect_std` when a real `S`
/// is bound into `RawContext` (via `Layer::succeed`, `Layer::effect`, `provide_service`, etc.).
#[derive(Clone, Copy)]
pub struct ServiceWitness<S: Service> {
    _private: (),
    _marker: PhantomData<fn() -> S>,
}

/// Capability trait proving environment `Self` provides service `S`.
pub trait Has<S: Service>: 'static {
    fn witness(&self) -> ServiceWitness<S>;
}

/// Environment containing a single service `S`, constructible only by `effect_std`.
pub struct Single<S: Service>(ServiceWitness<S>);

impl<S: Service> Has<S> for Single<S> {
    fn witness(&self) -> ServiceWitness<S> {
        self.0
    }
}
```

Because `ServiceWitness<S>` has a private field inside `effect_std`, external crates cannot construct a `ServiceWitness<S>` value without going through `effect_std`'s layer/provision builders (`Layer::succeed`, `Layer::effect`, `AppEnv::layer`, `merge_layers!`, `provide_service!`, `provide!`).

#### Compile-Time Requirement Checking Across All 6 Core Operations

1. **Composition / widening (automatic):** Inside any function generic over `R: Has<CartStore> + Has<Logger>`, calling `CartStore::get::<R>()` (`R: Has<CartStore>`) and `Logger::info(...)` (any `R`) unifies directly to the enclosing `R` with zero manual widening. For concrete-`R` effects (e.g., stored in a struct field as `Effect<Cart, StoreError, NoRequirements>`), `Effect::widen::<NewR>()` (available when `R = NoRequirements`) or `Effect::contramap_env(|new_r: &NewR| ...)` lifts them cleanly into any richer `NewR`.
2. **Scoped resources (`ScopedEffect`):** `ScopedEffect<A, E, R>` keeps `Scope` orthogonal to `R`. Calling `Effect::scoped(eff)` eliminates the `Scope` requirement and returns `Effect<A, E, R>` directly, preserving every remaining service bound on `R`. (`Scope` also implements `Service` for explicit `Has<Scope>` / `Effect::scope()` access.)
3. **Full provision (`provide_service` & `provide`):**
   - Single service: `effect.provide_service(live_cart_store)` instantiates `R = Single<CartStore>` and returns `Effect<A, E, NoRequirements>`.
   - Full layer: `effect.provide(app_layer)` takes `Layer<Out, LayerE, In>` where `Out` satisfies `effect`'s `R` bounds and returns `Effect<A, E, In>` (or combined error when `LayerE` differs from `E`, via `provide_with_error` / `E: From<LayerE>`).
4. **Multi-service `Layer` composition (100% sound):**
   - **Named environment (`#[environment]`):**
     ```rust
     #[environment]
     pub struct AppEnv(CartStore, Logger);

     // Macro generates private `ServiceWitness` fields, `Has<CartStore>` and `Has<Logger>` impls,
     // and a compile-time-verified factory:
     //   pub fn layer<E, RIn>(
     //       cart_store: Layer<Single<CartStore>, E, RIn>,
     //       logger: Layer<Single<Logger>, E, RIn>,
     //   ) -> Layer<AppEnv, E, RIn>
     let app_layer = AppEnv::layer(CartStore::live_layer(), Logger::live_layer());
     ```
     Omitting a layer or passing the wrong service layer is a `rustc` compile error.
   - **Inline merging (`merge_layers!`):**
     ```rust
     let app_layer = merge_layers!(CartStore::live_layer(), Logger::live_layer());
     ```
     Synthesizes a local unforgeable environment struct implementing `Has<S>` for every merged layer's output service.
5. **Partial provision (`provide_service!` & `provide!`):** Because Rust coherence forbids overlapping blanket `impl<S, T, Rest: Has<T>> Has<T> for Provide<S, Rest>`, partial elimination uses a proc macro mirroring Swift's `#provideService` / `#provide`:
   ```rust
   let needs_logger = provide_service!(
       CartStore => live_cart_store,
       in: load_cart("42".into()),
       remaining: [Logger]
   );
   // Generic over any `R: Has<Logger>`, eliminating `Has<CartStore>` statically.
   ```
   The macro synthesizes a local wrapper struct implementing `Has<CartStore>` (via `effect_std`'s witness) and `Has<Logger>` (delegating to `R`), checking at compile time that `load_cart` requires no unlisted service (e.g., forgetting `Analytics` fails to compile).
6. **Execution boundary (`Effect::run` & `ManagedRuntime`):**
   - `Effect::run(effect)` accepts **only** `Effect<A, E, NoRequirements>`.
   - `ManagedRuntime<Out, LayerE>::run(effect)` instantiates `effect`'s `R = Out`, so `rustc` rejects any effect requiring a `Has<S>` not satisfied by `Out`.

---

### 5. Module-by-Module Specification (Pinned to Effect 4.1.7)

All names, semantics, and edge cases follow `effect@4.1.7` unless explicitly listed in the [Deviation Ledger](#deviation-ledger-rust-vs-effect-417-typescript).

#### 1. `Cause<E>` and `Done<A>`

Effect 4 flattened `Cause` from a recursive tree into a flat list of `Reason` values:

```rust
#[derive(Debug, Clone)]
pub enum Reason<E> {
    Fail(E),
    Die(Defect),
    Interrupt { fiber_id: Option<FiberId> },
}

#[derive(Debug, Clone)]
pub struct Cause<E> {
    pub reasons: Vec<Reason<E>>,
    pub annotations: CauseAnnotations,
}

/// Graceful completion signal used by `Queue`, `Schedule`, and future `Stream`/`Pull`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done<A = ()>(pub A);
```

- **Constructors:** `Cause::empty()`, `Cause::fail(e)`, `Cause::die(defect)`, `Cause::interrupt(fiber_id)`, `Cause::from_reasons(reasons)`, `Cause::combine(a, b)`, `Cause::annotate(key, value)`.
- **Predicates (Effect 4 names):** `has_fails()`, `has_dies()`, `has_interrupts()`, `has_interrupts_only()`, `is_empty()`.
- **Extractors:** `find_error() -> Result<&E, &Cause<E>>`, `into_error() -> Result<E, Cause<E>>`, `find_error_option() -> Option<&E>`, `find_defect() -> Result<&Defect, &Cause<E>>`, `find_interrupt() -> Option<Option<FiberId>>`, `failures()`, `defects()`, `interruptors() -> HashSet<FiberId>`.
- **Transformations:** `map_error<E2>(f: impl FnOnce(E) -> E2) -> Cause<E2>` (maps `Fail` reasons while preserving `Die` and `Interrupt`).
- **Formatting:** `Display` + `pretty() -> String` (structured multi-line report with failure, defect, interruptors, spans, and source locations).
- **Effect 4 recovery semantics (mandatory):**
  - Typed recovery operators (`catch`, `catch_if`, `retry`, `or_else`) recover from `Fail` and `Fail + Interrupt` causes.
  - A `Fail + Die` cause bypasses typed recovery and propagates unless handled with `catch_defect` or `catch_cause`.

#### 2. `Exit<A, E>`

```rust
#[derive(Debug, Clone)]
pub enum Exit<A, E> {
    Success(A),
    Failure(Cause<E>),
}
```

- Constructors: `Exit::succeed(a)`, `Exit::fail(e)`, `Exit::fail_cause(cause)`, `Exit::die(defect)`, `Exit::interrupt(fiber_id)`.
- Predicates & extractors: `is_success()`, `is_failure()`, `has_fails()`, `has_dies()`, `has_interrupts()`, `map`, `map_error`, `into_result() -> Result<A, Cause<E>>`, `as_ref()`.

#### 3. `Effect<A, E, R>` & `ScopedEffect<A, E, R>`

- **Constructors:**
  - `Effect::succeed(a)` (`A: Clone + Send + Sync + 'static`), `Effect::succeed_once(a)` (`A: Send + 'static`), `Effect::fail(e)` (`E: Clone + Send + Sync + 'static`), `Effect::fail_sync(f)`, `Effect::fail_cause(cause)`, `Effect::die(defect)`, `Effect::sync(f)` (any `A: Send + 'static`), `Effect::try_sync(f)`, `Effect::suspend(f)`, `Effect::from_result(r)`, `Effect::from_option(o, or_else)`, `Effect::from_exit(exit)`.
  - **Rust / Tokio async interop:** `Effect::from_future(f: impl Fn() -> Fut + Send + Sync + 'static)`, `Effect::from_try_future(f)` (for `Future<Output = Result<A, E>>`), `Effect::async_callback(register)` (returns an optional canceler effect run on interruption).
  - **Generator / sequential execution:** `Effect::gen(f)` and `Effect::scoped_gen(f)` (backed by `RawGenDriver` synchronous `Future::poll` trampoline).
  - **Time & yielding:** `Effect::sleep(duration)`, `Effect::yield_now()`, `Effect::never()`.
- **Transformations & composition:** `map`, `as_value`, `as_void`, `flat_map`, `and_then`, `tap`, `tap_error`, `tap_cause`, `tap_defect`, `zip`, `zip_left`, `zip_right`, `flatten`, `widen`.
- **Error handling (Effect 4 names):** `map_error`, `catch`, `catch_if`, `catch_cause`, `catch_defect`, `or_else`, `or_die`, `either` (`Result<A, E>`), `option`, `exit`, `flip`, `ignore`, `sandbox`, `unsandbox`.
- **Resource management:** `acquire_release(acquire, release) -> ScopedEffect<A, E, R>`, `acquire_use_release(acquire, use_fn, release) -> Effect<B, E, R>`, `add_finalizer(f)`, `add_finalizer_exit(f)`, `ensuring(finalizer)`, `on_exit(f)`, `on_interrupt(f)`, `on_error(f)`, `Effect::scoped(scoped_eff) -> Effect<A, E, R>`, `Effect::scoped_with(f)`.
- **Interruption control:** `interrupt()`, `interruptible()`, `uninterruptible()`, `uninterruptible_mask(|restore| ...)`, `disconnect()`.
- **Concurrency & supervision:** `fork_child`, `fork_scoped`, `fork_in`, `fork_detach` (all with `ForkOptions` overloads), `Effect::all`, `Effect::for_each`, `Effect::race`, `Effect::race_all`, `timeout`, `timeout_option`, `timeout_or_else`, `delay`.
- **Scheduling & repetition:** `retry(schedule)`, `retry_n(n)`, `repeat(schedule)`, `repeat_n(n)`.
- **Observability & ambient state:** `with_span(name)`, `annotate_logs(key, value)`, `with_log_span(label)`, `locally(reference, value)`, `Effect::log`, `log_debug`, `log_info`, `log_warning`, `log_error`, `log_fatal`.
- **Context & provision:** `Effect::service::<S>()`, `Effect::reference::<Ref>()`, `provide_service`, `provide_context`, `provide` (plus `provide_local` opting out of shared `MemoMap`).
- **Top-level execution (only for `R = NoRequirements`):**
  - `Effect::run(self) -> impl Future<Output = Result<A, RunError<E>>>` (returns `Ok(a)`, `Err(RunError::Fail(e))`, `Err(RunError::Interrupted)`, or `Err(RunError::Defect(cause))`).
  - `Effect::run_exit(self) -> impl Future<Output = Exit<A, E>>`.
  - `Effect::run_fork(self) -> Fiber<A, E>`.
  - `Effect::run_sync(self) -> Result<A, RunError<E>>` and `Effect::run_sync_exit(self) -> Exit<A, E>` (runs synchronously without a Tokio runtime; defects with `AsyncInRunSyncDefect` if the effect attempts async suspension).

#### 4. `Fiber`, `SharedFiber`, `InterruptHandle`, `FiberSet`, `FiberMap`, `FiberHandle`

Rust's affine ownership model allows non-`Clone` return values (`File`, `TcpStream`) while still supporting shared multi-joiner fibers:

- **`Fiber<A, E>`:**
  - `id(&self) -> FiberId`
  - `interrupt_handle(&self) -> InterruptHandle` (cheaply `Clone`, allows interrupting/polling without moving `Fiber`)
  - `await_exit(self) -> Effect<Exit<A, E>>` (moves `A` out cleanly; works for any `A: Send + 'static`)
  - `join(self) -> Effect<A, E>` (moves `A` out; propagates `Cause` on failure)
  - `interrupt(self) -> Effect<Exit<A, E>>` and `interrupt_as(self, fiber_id) -> Effect<Exit<A, E>>`
  - `interrupt_fork(&self) -> Effect<()>`
  - `poll(&self) -> Effect<Option<Exit<(), ()>>>` / `is_done(&self) -> Effect<bool>`
  - `into_shared(self) -> SharedFiber<A, E>` (requires `A: Clone + Send + Sync + 'static`, `E: Clone + Send + Sync + 'static`; `SharedFiber` is `Clone` and supports `&self` `join()` / `await_exit()` from multiple callers).
- **`FiberSet<A, E>`:** Scoped set of live fibers (`make() -> ScopedEffect<FiberSet<A, E>>`, `run`, `add`, `size`, `await_empty`, `join`, `clear`). Interrupts all tracked fibers when its `Scope` closes.
- **`FiberMap<K, A, E>`:** Scoped keyed fiber registry (`K: Eq + Hash + Clone + Send + Sync + 'static`; `make`, `run(key, effect, only_if_missing)`, `get`, `has`, `remove`, `size`, `join`, `clear`). Replacing a key interrupts the previous fiber.
- **`FiberHandle<A, E>`:** Scoped single-slot fiber holder (`make`, `run(effect, only_if_missing)`, `get`, `clear`, `join`).

#### 5. `Scope` & `CloseableScope`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionStrategy {
    Sequential,
    Parallel,
    ParallelN(usize),
}
```

- `Scope`: `add_finalizer(f)`, `add_finalizer_exit(f)`, `fork(strategy: Option<ExecutionStrategy>) -> Effect<CloseableScope>`.
- `CloseableScope`: `CloseableScope::make(strategy) -> Effect<CloseableScope>`, `close(&self, exit: Exit<(), ()>) -> Effect<()>`, `as_scope(&self) -> Scope`.
- Finalizers execute in **reverse (LIFO)** order under `Sequential` (default) or concurrently under `Parallel` / `ParallelN`, always uninterruptibly, combining all failures/defects into one flat `Cause`. Adding a finalizer to an already-closed scope executes it immediately with the closing `Exit`.

#### 6. `Context<R>`, `Service`, and `Reference`

Matches Effect 4's unified `Context` (`Service` + `Reference`):

```rust
pub trait Reference: Send + Sync + 'static {
    type Value: Clone + Send + Sync + 'static;
    const ID: &'static str;
    fn default_value() -> Self::Value;
}

pub struct Context<R = NoRequirements> { ... }
```

- `Context::empty() -> Context<NoRequirements>`, `Context::make(service) -> Context<Single<S>>`, `get::<S>(&self) -> &S` (compile-time checked via `R: Has<S>`), `get_option::<S>(&self) -> Option<&S>`, `get_reference::<Ref>(&self) -> Ref::Value`, `with_reference::<Ref>(&self, value) -> Self`.
- **Built-in `References` (require `NoRequirements`):**
  - `References::Clock` (default: `LiveClock` backed by `std::time::SystemTime` / `tokio::time::sleep`)
  - `References::Scheduler` (default: `TokioScheduler`)
  - `References::Random` (default: `LiveRandom`)
  - `References::Logger` (default: structured stderr logger with optional `tracing` bridge)
  - `References::MinimumLogLevel` (default: `LogLevel::Info`)
  - `References::CurrentLogAnnotations` (default: empty map)
  - `References::CurrentLogSpans` (default: empty list)
  - `References::CurrentConcurrency` (default: `Concurrency::Unbounded`)
  - `References::MaxOpsBeforeYield` (default: `2048`)
  - `References::CurrentMemoMap` (default: `None`; created per `ManagedRuntime` or root `provide`)
  - `References::Tracer` (default: no-op/span-recording tracer)

#### 7. `Layer<Out, E, In>`

```rust
pub struct Layer<Out, E = Infallible, In = NoRequirements> {
    raw: RawLayer,
    _marker: PhantomData<fn(&In) -> Result<Out, E>>,
}
```

- **Constructors:** `Layer::succeed(service)`, `Layer::sync(f)`, `Layer::effect(effect)`, `Layer::scoped(scoped_effect)` (resources acquired during construction are released when the layer's scope closes), `Layer::effect_discard(effect)`, `Layer::scoped_discard(scoped_effect)`, `Layer::empty()`.
- **Composition:**
  - Vertical wiring: `layer.provide(dependency_layer)` (requires `DepOut` to satisfy `layer`'s `In` bounds; returns `Layer<Out, E, DepIn>`).
  - Horizontal merging: `AppEnv::layer(l1, l2, ...)` (via `#[environment]`) and `merge_layers!(l1, l2, ...)`.
  - `Layer::fresh(layer)` (opts out of `MemoMap` sharing).
- **Error handling & observation:** `catch`, `catch_cause`, `or_else`, `or_die`, `retry`, `tap`, `tap_cause`, `tap_error`.
- **Memoization (Effect 4 semantics):** Within a `MemoMap`, each layer instance (`LayerId`) builds once and is shared across diamond dependents; nested `Effect::provide(layer)` forks the ambient `MemoMap` and reuses layers already built by enclosing scopes unless `provide_local` or `Layer::fresh` is used.
- **Building:** `Layer::build(layer) -> ScopedEffect<Context<Out>, E, In>`, `Layer::build_with_scope(layer, scope)`, `MemoMap::make()`.

#### 8. `ManagedRuntime<Out, LayerE>`

```rust
pub struct ManagedRuntime<Out, LayerE = Infallible> { ... }
```

- `ManagedRuntime::make(layer: Layer<Out, LayerE, NoRequirements>) -> Self`
- `ManagedRuntime::make_with_memo_map(layer, memo_map) -> Self`
- `run<A, E>(&self, effect: Effect<A, E, Out>) -> impl Future<Output = Result<A, RunError<E, LayerE>>>` (also accepts `NoRequirements` via `run_pure` or polymorphic `R` where `Out` satisfies `R`'s `Has<S>` bounds!)
- `run_exit`, `run_fork`, `run_sync`, `run_sync_exit`
- `dispose(&self) -> impl Future<Output = ()>` and `dispose_effect(&self) -> Effect<()>` (closes the runtime's layer scope, running all layer finalizers in LIFO order).
- Builds its `Layer` lazily on first use, deduplicated under concurrency via a single shared `OnceCell`/flight future, and caches the built `Context` (or build `Cause`).

#### 9. `Ref<A>` & `SynchronizedRef<A>`

- **`Ref<A: Clone + Send + Sync + 'static>`** (backed by `std::sync::Mutex` / `RwLock`): `make`, `make_unsafe`, `get`, `set`, `get_and_set`, `update`, `update_and_get`, `get_and_update`, `modify`, `update_some`, `modify_some`.
- **`SynchronizedRef<A: Clone + Send + Sync + 'static>`** (backed by `tokio::sync::Mutex` so effectful updates are serialized and interruptible while waiting for the lock): `make`, `make_unsafe`, `get`, `set`, `get_and_set`, `update`, `update_effect`, `update_and_get_effect`, `get_and_update_effect`, `modify`, `modify_effect`, `modify_some_effect` (Effect 4 signature returning `Effect<(B, Option<A>), E, R>`).

#### 10. `Deferred<A, E>`

Single-assignment async cell (`A: Clone + Send + Sync + 'static`, `E: Clone + Send + Sync + 'static`):

- `Deferred::make()`, `Deferred::make_unsafe()`
- `await_(&self) -> Effect<A, E>` (interruptible), `poll(&self) -> Effect<Option<Exit<A, E>>>`, `is_done(&self) -> Effect<bool>`
- `succeed`, `fail`, `fail_cause`, `die`, `interrupt`, `interrupt_with`, `done`, `done_unsafe`, `complete`, `complete_with`.

#### 11. `Queue<A, E>` (Effect 4 Unified Queue + Mailbox)

Supports typed terminal failures and graceful `Done` completion:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueStrategy {
    Suspend,  // Backpressure: `offer` suspends when full
    Dropping, // Drops incoming item when full (returns false)
    Sliding,  // Drops oldest buffered item when full
}
```

- Constructors: `Queue::make(capacity, strategy)`, `Queue::bounded(capacity)`, `Queue::unbounded()`, `Queue::dropping(capacity)`, `Queue::sliding(capacity)`.
- Queries: `capacity()`, `size()`, `is_empty()`, `is_full()`.
- `Enqueue<A, E>` trait & methods: `offer`, `offer_unsafe`, `offer_all`, `end`, `end_unsafe`, `fail`, `fail_cause`, `fail_cause_unsafe`, `shutdown`.
- `Dequeue<A, E>` trait & methods: `take` (fails with `QueueError::Error(E)` or `QueueError::Done`), `take_all`, `take_between(min, max)`, `poll`, `peek`, `clear`, `await_shutdown`.
- Suspension on `offer` (`Suspend`) and `take` is fully interruptible without dropping buffered items or leaking waiters.

#### 12. `PubSub<A>`

- Constructors: `PubSub::bounded(capacity)`, `PubSub::unbounded()`, `PubSub::dropping(capacity)`, `PubSub::sliding(capacity)`.
- Operations: `publish`, `publish_unsafe`, `publish_all`, `subscribe() -> ScopedEffect<Subscription<A>>` (automatically unsubscribes when its `Scope` closes), `shutdown`, `await_shutdown`, `size`, `capacity`.

#### 13. `Semaphore` & `Latch`

- **`Semaphore`:** `make(permits)`, `make_unsafe(permits)`, `with_permits(n, effect)` (interruptible wait, uninterruptible acquire/release; preserves `effect`'s `R`), `with_permits_if_available(n, effect)`, `take(n)`, `release(n)`, `resize(permits)`.
  - **`PartitionedSemaphore<K: Eq + Hash + Clone + Send + Sync + 'static>`:** `make_partitioned(permits)`, `with_permits(key, permits, effect)`.
- **`Latch`:** `make(open)`, `make_unsafe(open)`, `open()`, `open_unsafe()`, `close()`, `close_unsafe()`, `release()`, `await_()`, `when_open(effect)`.

#### 14. `Schedule<Out, In, E, R>`

Matches Effect 4's relative-duration `Schedule` design using `std::time::Duration`:

```rust
#[derive(Debug, Clone)]
pub struct ScheduleMetadata<In, Out> {
    pub input: In,
    pub output: Out,
    pub attempt: usize,
    pub duration: Duration,
    pub elapsed: Duration,
}
```

- Step representation: `Schedule::from_step`, `to_step`, `to_step_with_sleep` (steps yield `(Out, Duration)` and terminate via `Done`).
- Constructors: `forever`, `recurs(n)`, `once`, `spaced(duration)`, `fixed(duration)`, `windowed(duration)`, `exponential(base, factor)`, `fibonacci(one)`, `linear(base)`, `identity`, `unfold`, `from_delay`, `cron(expression)` (Vixie cron semantics).
- Combinators (Effect 4 names): `map`, `map_effect`, `tap`, `while_`, `add_delay`, `modify_delay`, `jittered` (`0.8..=1.2` multiplier via `References::Random`), `max` (Effect 4 `intersect`), `min` (Effect 4 `union`), `concat` / `concat_result` (Effect 4 `andThen` / `andThenEither`), `up_to(times, duration)`, `during(duration)`, `collect_outputs`.

---

### 6. Authoring & Requirement Macros (`effect_macros`)

Because Rust's `async` blocks compile to compiler-generated state machines that `effect_rt`'s `RawGenDriver` polls synchronously on the trampoline, `effect_macros` does **not** need fragile syntactic CPS rewriting of Rust's control flow (`if`, `match`, `for`, `while`, `?`, borrows, `Drop` all work natively!). Instead, `effect_macros` provides clean, hygienic ergonomics over `Effect::gen`, `Service`, and `Has<S>`:

1. **`#[effect_fn]` / `#[effect_fn("span_name")]` / `#[effect_fn("span_name", requires(A, B))]`:**
   - Inspects the function's return type (`Effect` vs `ScopedEffect`) and wraps the body in `Effect::gen` (or `Effect::scoped_gen`) plus `.with_span(name)` with call-site `file!()`/`line!()`.
   - Rewrites `yield_!(ServiceType)` into `__y.service::<ServiceType>().await` and `yield_!(expr)` into `__y.run(expr).await` (or `__y.scoped(expr).await` for `ScopedEffect` inside a scoped body).
   - Optional `requires(CartStore, Logger)` adds `<R: Has<CartStore> + Has<Logger>>` automatically when the function signature omits explicit generic bounds.
2. **`effect! { ... }`, `scoped! { ... }`, `scoped_effect! { ... }`:**
   - Inline block macros mirroring Swift's `#effect`, `#scoped`, and `#scopedEffect` (with optional leading `"span_name",` argument).
3. **`yield_!(...)`:**
   - Real exported macro so invoking `yield_!` outside `effect!`, `scoped!`, `scoped_effect!`, or `#[effect_fn]` emits a direct `compile_error!` diagnostic rather than an obscure unresolved-macro error.
4. **`#[service("namespace/Name")]`:**
   - Generates `impl Service for Name { const ID: &'static str = "namespace/Name"; }` plus inherent helpers `Name::get()`, `Name::use_effect(...)`, `Name::use_sync(...)`, `Name::layer(...)`, `Name::layer_effect(...)`, and `Name::layer_scoped(...)`.
5. **`#[environment]`:**
   - Applied to `pub struct AppEnv(CartStore, Logger);` (tuple or named-field struct of services), replaces the fields with private unforgeable `ServiceWitness<S>` fields, emits `impl Has<S> for AppEnv` for each service, and synthesizes a compile-time-verified `AppEnv::layer(...) -> Layer<AppEnv, E, RIn>`.
6. **`merge_layers!(l1, l2, ...)`:**
   - Synthesizes a local unforgeable environment struct implementing `Has<S>` for every input layer's service output.
7. **`provide_service!(S => impl_val, in: expr, remaining: [B, ...])` & `provide!(layer, in: expr, remaining: [B, ...])`:**
   - Synthesizes a local witness wrapper struct eliminating the provided service(s) while preserving `Has<B>` for all listed remaining services and rejecting any unlisted requirement at compile time.

---

### 7. Testing Support (`effect_testing`)

Mirrors Effect 4's `effect/testing/TestClock` and Swift's `EffectTesting`:

- **`TestExecutor`:** Runs the test runtime on a single-threaded Tokio `current_thread` runtime + `LocalSet` paired with an atomic active-fiber / parked-waiter counter. `drain_until_quiescent()` pumps Tokio task turns until every live fiber registered with the test runtime has either completed or parked on a `TestClock` sleeper, `Deferred`, `Queue`, `Semaphore`, or `Latch`.
- **`TestClock`:**
  - `TestClock::layer(initial_time)` replaces `References::Clock` in `Context`.
  - `TestClock::adjust(duration) -> Effect<()>`:
    1. Drains `TestExecutor` until all live fibers are quiescent.
    2. Pops and wakes sleepers in exact chronological virtual-time order up to `current_time + duration`, draining `TestExecutor` to quiescence between each wake-up tick (so chained schedules like `Schedule::spaced(Duration::from_secs(1))` fire at exact virtual ticks `1s`, `2s`, `3s`).
    3. Advances `current_time` to the target instant and drains to quiescence one final time.
  - `TestClock::set_time(instant)`: jumps virtual time directly with identical chronological wake-up semantics.
- **`TestRandom`:** Deterministic seeded PRNG (`TestRandom::layer(seed)` / `feed_u64s` / `feed_f64s` / `feed_bools`).
- **`TestLogger`:** Captures structured log entries (`level`, `message`, `annotations`, `spans`, `cause`) in memory for assertions.
- **`#[effect_test]` & `run_effect_test`:**
  ```rust
  #[effect_test]
  fn retries_with_exponential_backoff() -> Effect<(), TransientError> {
      effect! {
          let attempts = yield_!(Ref::make(0usize));
          let fiber = yield_!(
              effect! {
                  let n = yield_!(attempts.update_and_get(|n| n + 1));
                  if n < 3 {
                      return Err(TransientError);
                  }
                  Ok("ok")
              }
              .retry(Schedule::exponential(Duration::from_secs(1), 2.0))
              .fork_child()
          );
          yield_!(TestClock::adjust(Duration::from_secs(1)));
          assert_eq!(yield_!(attempts.get()), 2);
          yield_!(TestClock::adjust(Duration::from_secs(2)));
          let value = yield_!(fiber.join());
          assert_eq!(value, "ok");
          Ok(())
      }
  }
  ```

---

### 8. Deviation Ledger (Rust vs. Effect 4.1.7 TypeScript)

Every intentional departure from `effect@4.1.7` TypeScript is recorded here:

| Area                                                           | Effect 4.1.7 (TypeScript)                                                                                                                                                                      | Rust Projection (`effect_std` / `effect_rt`)                                                                                                                                                                                                                                | Reason                                                                                                                                                                           |
| -------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Variance & encoding of `Requirements` (`R`)**                | Covariant union `CartStore \| Logger` with `never` and `Exclude<R, ROut>`.                                                                                                                     | Contravariant capability bounds `R: Has<CartStore> + Has<Logger>` with `NoRequirements`, unforgeable `ServiceWitness<S>`, `#[environment]`, `merge_layers!`, `provide_service!`, `provide!`, and orthogonal `ScopedEffect`.                                                 | Rust has no structural union types or multi-trait non-auto objects; trait bounds give commutativity, idempotence, and automatic widening natively in `rustc`.                    |
| **Multi-error unions**                                         | `Effect<A, E1 \| E2, R>` automatically widens error unions.                                                                                                                                    | Distinct errors convert via `From` / `.map_err(...)` into a sum enum (or `Box<dyn Error + Send + Sync>` when dynamic errors are desired).                                                                                                                                   | Idiomatic Rust error handling (`enum` + `From` / `?`); Rust has no anonymous union types.                                                                                        |
| **`dual` & `pipe`**                                            | Runtime `dual` supporting data-first and `pipe(...)` data-last calls.                                                                                                                          | Idiomatic Rust fluent method chaining (`eff.map(f).flat_map(g)`) plus associated constructors (`Effect::succeed`, `Effect::all`).                                                                                                                                           | Zero dispatch overhead and idiomatic Rust style.                                                                                                                                 |
| **Sequential authoring (`Effect.gen`)**                        | JavaScript `function*` generators with `yield*`.                                                                                                                                               | `Effect::generator(\|y\| async move { ... })` (Rust 2024 reserves `gen`) + `#[effect_fn]` / `effect!` / `yield_!` driven by a synchronous `Future::poll` trampoline.                                                                                                        | Rust lacks stable coroutines (`yield` is reserved); `Future` state machines give full Rust syntax (`?`, `match`, `for`, borrows, `Drop`) with zero Tokio overhead on pure steps. |
| **Standard library types**                                     | Custom `Option`, `Result`/`Either`, `Duration` modules.                                                                                                                                        | Native `Option<T>`, `Result<T, E>`, `std::time::Duration`, `std::convert::Infallible`.                                                                                                                                                                                      | Idiomatic Rust ecosystem interoperability.                                                                                                                                       |
| **Ownership & `Clone` on `Fiber::join` and `Effect::succeed`** | GC references allow freely re-running `Effect.succeed(x)` and joining a `Fiber` multiple times.                                                                                                | `Effect::succeed(a)` requires `A: Clone + Send + Sync + 'static` (while `Effect::sync` / `Effect::gen` accept any non-`Clone` `A: Send + 'static`); `Fiber::join(self)` moves `A` once, and `Fiber::into_shared()` returns a `Clone` `SharedFiber<A, E>` for multi-joiners. | Respects Rust's affine ownership so non-`Clone` handles (`File`, `TcpStream`) work naturally without forcing `Arc` everywhere.                                                   |
| **Default scheduler**                                          | Single-threaded JS event loop.                                                                                                                                                                 | Multi-threaded or `current_thread` Tokio runtime in live mode; a deterministic `TestExecutor` on a single-threaded `current_thread` runtime in `effect_testing` (no `LocalSet`: fibers are `Send`).                                                                         | Matches Tokio-first Rust servers and CLIs while preserving deterministic single-threaded testing.                                                                                |
| **Failures several observers see**                             | Layer build failures and `FiberSet.join` failures are shared references.                                                                                                                       | Layer failure types and `FiberSet`/`FiberMap`/`FiberHandle` failure types are `Clone`: `Effect::provide` requires it (`provide_with_error` converts with `From`), and `join` reports a copy while the fiber's joiner receives the original.                                 | A typed failure moves out of the runtime once; a failure several dependents observe is copied rather than shared.                                                                |
| **Recovery skipped by interruption**                           | A `catch*`/`mapError` handler skipped because the fiber is interrupted leaves the failure in the cause.                                                                                        | The skipped handler's typed failures are dropped and the fiber ends interrupted; defects stay.                                                                                                                                                                              | The failures would otherwise reach code typed for the handler's output and surface as `TypeMismatchDefect`.                                                                      |
| **Merging and partial provision**                              | `Layer.merge` and `provide` compute union and `Exclude` types.                                                                                                                                 | `merge_layers!`, `provide_service!`, and `provide!` need each service type visible (`Service => layer`, `Type::fn(…)`, or `[A, B] => env_layer`); partial provision works on effects still generic over their environment.                                                  | Coherence forbids generic `Has<S1>` and `Has<S2>` impls on one type, and a macro cannot infer types.                                                                             |
| **Queue**                                                      | Offers re-run freely; `clear` and `await` carry the queue's error; `takeBetween` can hang after the queue ends (Effect #8563); an interrupted offer keeps its item after `end` (Effect #8564). | Offers are single-use (items move into the queue); `clear` and `await_shutdown` are infallible; `take_between` returns what is left once the queue ends; an interrupted offer withdraws its item.                                                                           | Ownership, and the two upstream bugs.                                                                                                                                            |
| **`PartitionedSemaphore` fairness**                            | Permits go round robin across partitions, one at a time.                                                                                                                                       | The partition whose turn it is keeps receiving permits until its oldest waiter has all it asked for.                                                                                                                                                                        | Per-permit round robin deadlocks two waiters that each need several permits.                                                                                                     |
| **`Schedule`**                                                 | `Cron` takes an optional seconds field and the host time zone; `max`/`min` take arrays; options objects; steps own their inputs.                                                               | Five-field UTC `Cron`, parsed when built; binary `max`/`min`; `up_to(Option<usize>, Option<Duration>)`; steps receive `&In`; zero delays do not sleep; `linear`, `unfold`, `from_delay`, and `collect_outputs` follow Effect 3, which 4.1.7 lacks.                          | No time-zone dependency, no options objects, no input clones, and zero-delay schedules under `run_sync`.                                                                         |
| **Logging and tracing**                                        | A pretty local-time log line; `logTrace`; spans with ids and parents.                                                                                                                          | A single-line logfmt entry in UTC; no `log_trace` (`Trace` is a minimum level); tracer spans carry name, fiber, and start time; spans attach no call-site location.                                                                                                         | No time-zone dependency, and a minimal first tracer surface that can grow without breaking changes.                                                                              |

Departures from this proposal's own text, decided during implementation:

- `Effect::gen` and `Effect::scoped_gen` are `Effect::generator` and `ScopedEffect::generator`, because Rust 2024 reserves `gen`.
- `SynchronizedRef` serializes updates with a one-permit `Semaphore`, as Effect 4 does, rather than `tokio::sync::Mutex`.
- `MemoMap::new()` replaces `MemoMap::make()`; `ManagedRuntime::run_exit` returns `Result<Exit<A, E>, Cause<LayerE>>`; there is no `run_pure`, since generic effects unify with the runtime's environment and `NoRequirements` effects use `widen`.
- `Effect::contramap_env` is not provided: its proof closure is never called and can diverge, so no sound form exists without a type-level subset relation between environments.
- The `#[service]` helper `get` is generic over the failure type as well (`get::<E, R>()`), and `locally::<Ref>(value)` names the reference as a type parameter.
- `cargo package` still notes that each crate's integration tests and benchmark are left out of its `.crate`, whose `include` allowlist ships only `src/` and the README; the gate's zero-warnings bar applies to the compiler, Clippy, and rustdoc, which deny warnings.
- Added because listed features need them: `Effect::run_with`/`run_exit_with`/`run_fork_with`, `Layer::succeed_context`, `ScopedEffect::provide_scope`, `fork_scoped_with`/`fork_in_with`, the `Subscription` take methods, and `SeededRandom` in `effect_rt`; `#[effect_test]` is re-exported by `effect_testing`.

## Acceptance criteria

- [x] **Effect 4.1.7 behavioral oracle suite:** Unit and integration tests across `effect_rt`, `effect_std`, and `effect_testing` verify all 14 core modules (`Cause`, `Exit`, `Done`, `Effect`, `ScopedEffect`, `Fiber`/`SharedFiber`/`FiberSet`/`FiberMap`/`FiberHandle`, `Scope`/`CloseableScope`, `Context`/`Service`/`Reference`/`References`, `Layer`/`MemoMap`, `ManagedRuntime`, `Ref`/`SynchronizedRef`, `Deferred`, `Queue` all 3 strategies, `PubSub`, `Semaphore`/`PartitionedSemaphore`, `Latch`, `Schedule`, `TestClock`/`TestExecutor`/`TestRandom`/`TestLogger`), including `Fail + Die` recovery bypass, `uninterruptible_mask` nesting, LIFO finalizers on closed scopes, diamond `MemoMap` deduplication, and Tokio future-drop external interruption honoring async finalizers.
- [x] **Compile-time requirement & macro verification (`trybuild`):** Positive and negative compile-fail tests prove: running an effect with unsatisfied `Has<S>` fails at `Effect::run` and `ManagedRuntime::run`; missing a service in `#[environment]` / `merge_layers!` fails; missing a remaining service in `provide_service!` / `provide!` fails; external crates cannot construct `ServiceWitness<S>`; `yield_!` outside `effect!`/`#[effect_fn]` produces a direct `compile_error!`; and raw non-Effect `.await` inside `Effect::gen` produces `RawAwaitInsideEffectGenDefect`.
- [x] **Two-layer boundary parity:** Tests verify `Effect::into_raw()` / `Effect::from_raw()` round-trips and confirm type mismatches at raw boundaries surface as `Cause::die(TypeMismatchDefect)`.
- [x] **Concurrency stress & performance baseline:** Multi-threaded Tokio stress tests covering cancellation storms, high-contention `Queue`/`PubSub`/`Ref`/`Semaphore`/`Deferred`/`FiberMap`, and concurrent `ManagedRuntime` init/dispose pass cleanly; a benchmark records 1,000,000-step pure trampoline throughput via `effect!` vs plain `tokio::spawn` baseline.
- [x] **Facade crate, per-crate versioning, & full workspace gate:** `mise run check` (`test`, `doc` with `-D warnings`, `package`, `consumer` exercising all five packaged `.crate` tarballs from outside via both `core_effect::prelude::*`—including default and `--features testing` builds—and direct `effect_*` imports, `publish:dry-run`, `hk check --all`, `validate`) passes on Linux, macOS, and Windows CI with zero warnings, `#![forbid(unsafe_code)]` enforced on `effect_std`, `effect_macros`, `effect_testing`, and `core_effect`, and per-crate `[packages.<name>]` versioning verified with `knope --dry-run`.

## Compatibility

No compatibility impact. No version has been published to crates.io yet; the four existing workspace crates currently hold `0.0.0` placeholder stubs and `core_effect` is a new facade crate.

## Implications on adoption

- Applications, CLIs, and templates can adopt a single dependency (`core_effect`) and `use core_effect::prelude::*;` (pulling `effect_std`, `effect_rt`, `effect_macros`, and minimal `tokio` features `rt`, `sync`, `time`, `macros`, with `syn`/`quote`/`proc-macro2` at compile time only).
- Narrow libraries that want a minimal dependency graph can depend directly on `effect_std` or `effect_rt` without pulling the facade crate.
- Downstream crates enable testing helpers either under `[dev-dependencies]` via `effect_testing` or via `core_effect = { ..., features = ["testing"] }` in dev-dependencies so test utilities never enter production binaries.
- Unblocks the `effect-rust` capability required to migrate the `agent-cli` and `cargo-package` project templates onto Effect.
- Reversibility: fully reversible before `0.1.0` publication.

## Scope

- Switch workspace packaging to independent per-crate versioning (`crates/*/Cargo.toml`, `knope.toml` `[packages.<name>]`, `consumer/Cargo.toml`, `mise.toml`, `AGENTS.md`, `README.md`, `.agents/commit-scopes`).
- Implement `effect_rt` (erased types, Tokio-first trampoline, `CURRENT_FIBER` `tokio::task_local!`, cooperative `InterruptSignal`, supervision, `RawScope`, `RawContext`, `RawLayer`/`MemoMap`, `RawGenDriver`).
- Implement `effect_std` (full 14-module Effect 4.1.7 typed API, `Has<S>` + `ServiceWitness<S>`, `ManagedRuntime`, Tokio interop, `prelude`, re-exports of `effect_macros`).
- Implement `effect_macros` (`#[effect_fn]`, `effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `#[service]`, `#[environment]`, `merge_layers!`, `provide_service!`, `provide!`, `#[effect_test]`).
- Implement `effect_testing` (`TestExecutor`, `TestClock`, `TestRandom`, `TestLogger`, `run_effect_test`).
- Implement `core_effect` (umbrella/facade crate re-exporting `effect_std`, `effect_rt`, `effect_macros`, `core_effect::prelude`, and optional `testing` feature for `effect_testing`).
- Add comprehensive oracle tests, `trybuild` compile-fail tests, concurrency stress tests, and external [`consumer/`](../consumer/tests/public_api.rs) contract tests covering both `core_effect` and direct `effect_*` consumption.
- Add a getting-started guide in `guides/` and update crate READMEs and rustdoc examples.

### Out of scope

- `effect_stream` (`Stream`, `Sink`, `Channel`, `Pull`, `futures::Stream` interop) — deferred to a follow-up proposal once the core runtime and `Done` signal are established.
- `effect_schema` (codecs, validation, JSON Schema, `serde` integration) — deferred to a follow-up proposal.
- Platform and CLI service layers (`effect_cli`, HTTP, SQL, filesystem, process) — deferred to follow-up proposals built on `effect_std`.
- Non-Tokio async runtimes (`smol`, `async-std`, `no_std`, WASM) — excluded per [VISION.md](../VISION.md) non-goals for v1.
- CoreScript compiler state-machine codegen (`CoreGenerator` FFI/ABI) — CoreScript is not currently planned to target Rust.

## Preview

- Artifact: local packaged `.crate` verification (`mise run consumer`) and generated rustdoc (`mise run doc` → `target/doc/core_effect/index.html` and `target/doc/effect_std/index.html`), plus a prerelease `0.1.0-alpha.1` or path-override rehearsal inside a copy of `agent-cli` / `cargo-package` before publishing `0.1.0`.
- Reason: this repository's product is a library workspace; compiling a real downstream consumer against the unpacked `.crate` archives and reading the rendered rustdoc exercises the exact public API, facade crate `prelude`, macro expansion, compile-fail diagnostics, and crates.io packaging surface with zero premature publication risk.

## Policies and decisions checked

- [`policies/README.md`](../policies/README.md) — checked; no active policies exist yet.
- [`decisions/README.md`](../decisions/README.md) — checked; no active decisions exist yet.
- [`VISION.md`](../VISION.md) — checked; this proposal directly delivers the Minimum Viable Product and honors all five design principles.
- [`AGENTS.md`](../AGENTS.md) — checked; preserves `#![forbid(unsafe_code)]` on high-level crates, `consumer/` external testing, MIT licensing, and the `mise run check` gate.

## Future directions

- **`effect_stream`:** Pull-based streaming over `effect_rt` and `Cause::Done`, with `futures::Stream` / `tokio_stream` interop.
- **`effect_schema`:** Composable codecs, validation, JSON Schema generation, and `serde` integration.
- **`effect_cli` / `effect_http` / `effect_sql`:** Idiomatic Rust service layers for `agent-cli` and server applications.
- **`tracing` bridge:** Optional feature forwarding Effect log annotations and spans to `tracing::Span` / `tracing::Event`.

## Alternatives considered

- **Dropping `Requirements` (`R`) for a 2-parameter `Effect<A, E>`:** Simpler signatures, but discards compile-time missing-dependency checking—one of Effect's core guarantees and a primary goal in [VISION.md](../VISION.md). Polymorphic `R: Has<A> + Has<B>` gives static verification with minimal syntactic overhead.
- **Heterogeneous list (`Cons<A, Cons<B, Nil>>`) with phantom `Index` (`Here`/`There`):** Allows partial provision without proc macros, but leaks `There<There<Here>>` index parameters into every generic function signature and error message. `Has<S>` + `#[environment]` / `provide_service!` keeps signatures clean and readable.
- **Syntactic CPS proc-macro lowering (like Swift's `EffectMacros`):** Swift needed syntactic CPS lowering because Swift `async` cannot be polled synchronously without executor suspension. Rust's `Future::poll` IS an explicit compiler-generated stackless state machine, so driving `Effect::gen` synchronously on the trampoline gives 100% native Rust syntax (`?`, `match`, `for`, borrows, `Drop`) with far simpler macros and zero Tokio overhead on pure steps.
- **Runtime-agnostic async executor trait instead of Tokio-first:** Adds dynamic boxing and timer/task-local abstraction overhead across every hot path when every target Rust template (`agent-cli`, Rust services) already uses Tokio.
- **Single unified crate instead of `effect_rt` + `effect_std`:** Mixes low-level erased runtime internals with safe user-facing types, weakens the `#![forbid(unsafe_code)]` guarantee on the high-level surface, and prevents future `effect_*` crates from sharing one runtime layer cleanly.
- **Lockstep workspace versioning (`[package]` in `knope.toml`) without a facade crate:** Couples releases of `effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, and future `effect_*` crates together even when only one layer changes, forcing unnecessary major/minor bumps across stable crates. Independent per-crate versioning (`[packages.<name>]`) paired with the `core_effect` facade crate (like Remix, Pitlane, and Bevy) gives both independent release cadence and single-crate adoption ergonomics.

## Open questions

None.
