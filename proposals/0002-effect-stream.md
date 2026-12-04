---
id: proposal.0002
title: Pull-Based Streaming for CoreEffect (`effect_stream`)
authors: [Mark Malstrom]
status: draft
pull-request: https://github.com/corescript/core-effect-rs/pull/2
issues: []
supersedes: []
---

# Pull-Based Streaming for CoreEffect (`effect_stream`)

## Summary

Add pull-based, scoped, backpressured streaming to `core-effect-rs` through a new `#![forbid(unsafe_code)]` crate (`effect_stream`) implementing Effect 4.1.7's `Pull`, `Take`, `Channel`, `Sink`, `Stream`, and `SubscriptionRef`, plus `RcRef`, `RcMap`, and `ExecutionPlan` prerequisites, Tokio/`futures` interop, and `core_effect` facade re-exports.

## Motivation

`core-effect-rs` now provides Effect 4.1.7's core fiber runtime, concurrency primitives, scopes, layers, and virtual-time testing (Proposal 0001), but it has no streaming abstraction. That blocks three concrete needs:

1. **Platform services cannot match Effect 4's contract.** In `effect@4.1.7`, three of the five platform services required by `effect/cli` are defined directly in terms of `Stream` and `Sink`: `FileSystem` (`stream`, `sink`, `watch`), `Stdio` (`stdin` as `Stream`, `stdout`/`stderr` as `Sink`), and `ChildProcessSpawner` (`stdin` as `Sink`, `stdout`/`stderr`/`all` as `Stream`). Without `effect_stream`, the upcoming platform, CLI, and SQL proposals would either omit those methods or invent throwaway substitutes.
2. **Rust async streams lack Effect's resource, error, and environment guarantees.** `futures::Stream` / `tokio_stream::Stream` has no built-in typed `Requirements` (`R`), no `Cause<E>` separation between typed failures, defects, and cooperative interruption, and no asynchronous `Scope` finalization when a consumer stops early (`take`) or drops a stream mid-flight.
3. **Cross-language Effect parity.** Companion projections (`core-effect-ts` CS-0002 and `core-effect-swift` CS-0001 future work) share Effect 4's pull-based `Stream` / `Sink` / `Channel` model and the emerging `corescript/core-effect-conformance` suite.

Current workaround: callers manually loop over `Queue::take` or drop down to `tokio::io::AsyncRead` / `futures::Stream` outside `Effect`, losing scoped async cleanup, typed requirements, and `TestClock` determinism.

## Domain grounding

### Established context

- **Effect 4.1.7's pull-based streaming architecture** (direct source inspection at `Effect-TS/effect` commit `ddc5b589c6cb1e77b9e0ea6deaf8b9279b2d7050`, `packages/effect/src/`):
  - **`Pull.ts`:** A `Pull<A, E, Done, R>` is `Effect<A, E | Cause.Done<Done>, R>` (`Pull.ts:42`). Graceful completion is signaled through the error channel via `Cause.Done<Done>` rather than an `Option` wrapper, so `Pull` composes directly with `Effect` operators and short-circuits on end-of-stream.
  - **`Take.ts`:** `Take<A, E, Done>` is `NonEmptyReadonlyArray<A> | Exit<Done, E>` (`Take.ts:31`), representing one reified pull result (a non-empty chunk of elements, normal completion with `Done`, or failure with `Cause<E>`) for buffering across queues and pubsubs (`Take.toPull`).
  - **`Channel.ts`:** Unlike Effect 3's bespoke multi-opcode interpreter VM, Effect 4 represents a `Channel<OutElem, OutErr, OutDone, InElem, InErr, InDone, Env>` as a scoped pull transformer (`Channel.ts:311`): `(upstream: Pull<InElem, InErr, InDone>, scope: Scope) -> Effect<Pull<OutElem, OutErr, OutDone, EnvX>, EX, Env>`. Acquisition errors are caught into a failing `Pull` so downstream observes them uniformly on pull; `fromTransformBracket` (`Channel.ts:430`) forks a child scope for inner resource release when downstream stops early. `Channel.DefaultChunkSize` is `4096`.
  - **`Sink.ts`:** A `Sink<A, In, L, E, R>` consumes chunks from an upstream pull inside a `Scope` and yields `End<A, L> = [value: A, leftover?: NonEmptyReadonlyArray<L>]` (`Sink.ts:69-88`). Sinks can return unconsumed leftover elements so subsequent sinks in `Sink.flatMap` or `Stream.transduce` continue seamlessly without dropping input.
  - **`Stream.ts`:** A `Stream<A, E, R>` wraps a `Channel<NonEmptyReadonlyArray<A>, E, void, unknown, unknown, unknown, R>` (`Stream.ts:154`). Chunking amortizes fiber trampoline steps across batches of elements. Every stream runs in a `Scope` (`Stream.ts:12-28`):
    - `run*` consumers create a scope and close it before returning, regardless of completion, failure, defect, downstream early termination (`take`), or interruption.
    - `toPull` binds resources to the caller-provided `Scope`.
    - `ensuring`, `onExit`, and `scoped` / `acquireRelease` finalize when the stream ends on its own before downstream observes that end; abandoned streams finalize no later than when their scope closes.
    - `toQueue` and `toPubSub` fork a background producer fiber in the caller's scope that runs the stream to completion (releasing stream resources immediately on end, without waiting for the outer scope to close).
  - **`SubscriptionRef.ts`:** Combines an atomically updated state cell with a `PubSub<A>` and 1-permit `Semaphore` (`SubscriptionRef.ts:116-166`) so `changes(ref)` yields a `Stream<A>` beginning with the current value captured atomically with the subscription, followed by every subsequent update in order.
  - **Upstream dependencies of `Stream.ts` verified in source:** `Stream.ts` imports `RcMap` (`:68`, used by `groupByKey` at `:8968`), `RcRef` (`:69`, used by `share` at `:9613`), and `ExecutionPlan` (`:44`, used by `withExecutionPlan` at `:6637`). Neither `Stream`, `Sink`, `Channel`, nor `Pull` imports any `Schema` module.
  - **Upstream test inventory (`packages/effect/test/`):** `Pull.test.ts` (1.7 KB), `Channel.test.ts` (36 KB), `Sink.test.ts` (15 KB), `Stream.test.ts` (230 KB), `SubscriptionRef.test.ts` (4 KB), `RcRef.test.ts` (20 KB), `RcMap.test.ts` (29 KB), and `ExecutionPlan.test.ts` (23 KB).
- **Cross-runtime conformance (`corescript/core-effect-conformance`):** The sibling `core-effect-ts` effort has created `github:corescript/core-effect-conformance` to hold language-neutral JSON runtime `scenarios/` and data/schema `vectors/` verified against `effect@4.1.7` (`oracle-effect-4`) and shared across `core-effect-ts`, `core-effect-swift`, and `core-effect-rs`. Its initial directories cover core runtime areas (`core`, `cause`, `interruption`, `scope`, `context-layer`, `concurrency`, `schedule`, `test-clock`); streaming semantics (chunked pull, `Done` termination, early-stop scope finalization, `Sink` leftovers, `Channel` piping, `SubscriptionRef` ordering) are natural candidates for a shared `scenarios/stream/` family.

### Relevant constraints and principles

- [VISION.md](../VISION.md) explicitly names `effect_stream` under _Beyond the minimum_ ("Pull-based `Stream`, `Sink`, and `Channel` built on `Cause::Done` and `effect_rt`, with bidirectional `futures::Stream` / `tokio_stream` interop") and mandates five design principles: _Project the semantics, write idiomatic Rust_; _Separate the engine from the surface_; _Make invalid programs uncompilable_; _Tokio-first, never Tokio-leaking_; and _Narrow, composable `effect_*` crates_.
- [AGENTS.md](../AGENTS.md) requires `#![forbid(unsafe_code)]` on all high-level crates (`effect_stream`, `effect_std`, `core_effect`), independent per-crate versioning in [`knope.toml`](../knope.toml), external verification in [`consumer/`](../consumer/Cargo.toml), MIT licensing, and zero warnings under Clippy and rustdoc.
- Rust 2024 / workspace baseline ([`Cargo.toml`](../Cargo.toml)): `edition = "2024"`, `rust-version = "1.100"`, `missing_docs`, `missing_debug_implementations`, `unreachable_pub`, `must_use_candidate`, `missing_errors_doc`, `missing_panics_doc`, `allow_attributes` with required `reason`.
- **Rust ownership & concurrency realities:**
  - Rust has no anonymous union types (`E | Done<D>`), so `Pull` represents `Fail(E)` vs `Done(D)` with an explicit enum (`PullError<E, D>`), mirroring [`effect_std::QueueError`](../crates/effect_std/src/primitives/queue/mod.rs).
  - Non-`Clone` elements (e.g., open file handles, owned buffers, database rows) must move through `Stream<A, E, R>` without requiring `A: Clone` unless an operator genuinely duplicates elements (`broadcast`, `share`, `SubscriptionRef`).
  - `Stream<A, E, R>` values must be reusable (running a stream twice executes it independently from scratch, matching `Effect` laziness) and `Send + Sync + 'static` when their captured state is.

### Quality bar

- Scope finalization, interruption, backpressure, leftover preservation, and virtual-time (`TestClock`) behavior match `effect@4.1.7`'s streaming test suite across every covered operator, with any Rust-specific departure recorded in the [Deviation Ledger](#5-deviation-ledger-rust-vs-effect-417-typescript).
- No test relies on wall-clock timing; time-dependent stream operators (`throttle`, `debounce`, `grouped_within`, `spaced`, `tick`, `timeout`, `RcRef`/`RcMap` idle TTL) are verified deterministically with `effect_testing::TestClock`.
- Compile-time requirement checking (`R: Has<S>`) works seamlessly on `Stream`, `Sink`, and `Channel` and is verified with positive and negative (`trybuild`) tests.
- Zero `unsafe` code, zero warnings under `mise run check`, and full external coverage in `consumer/tests/`.

### Remaining uncertainty

- Whether `core_effect` should enable `effect_stream` by default or behind an opt-in `stream` feature (see [Open questions](#open-questions)).
- Whether byte-oriented streams (for `AsyncRead`/`AsyncWrite` and upcoming `effect_platform` services) should use `Stream<u8, E, R>` (backed by contiguous `Chunk<u8>`) or `Stream<bytes::Bytes, E, R>` (see [Open questions](#open-questions)).
- Whether `RcRef`, `RcMap`, and `ExecutionPlan` live in `effect_std` or `effect_stream` (see [Open questions](#open-questions)).
- Whether `corescript/core-effect-conformance` runner integration lands inside this proposal or in a dedicated cross-crate conformance proposal (see [Open questions](#open-questions)).

## Existing baseline

Proposal 0001 established the full Effect 4.1.7 core runtime across `effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, and `core_effect`:

- **What already exists and should be preserved:**
  - [`effect_std::Done`](../crates/effect_std/src/cause.rs) (`pub struct Done<A = ()>(pub A)`) and [`effect_std::QueueError`](../crates/effect_std/src/primitives/queue/mod.rs) (`#[non_exhaustive] pub enum QueueError<E> { Done, Error(E) }`), which establish the workspace convention for modeling Effect 4's `E | Cause.Done` pattern in Rust.
  - [`effect_rt`](../crates/effect_rt/src/lib.rs)'s `Effect`, `Scope`, `Queue`, `PubSub`, `Deferred`, `Semaphore`, `Latch`, and `FiberRegistry` (using Proposal 0004's unprefixed `effect_rt` names), which already own all wait-queue, cancellation, and LIFO async-finalizer semantics. Because Effect 4's `Channel` is a scoped `Pull` transformer rather than a separate bytecode VM, `effect_stream` needs **no** duplicate scheduler or separate channel interpreter in `effect_rt`.
  - [`effect_std::ScopedEffect`](../crates/effect_std/src/scoped/mod.rs), [`CloseableScope`](../crates/effect_std/src/scope.rs), [`Schedule`](../crates/effect_std/src/schedule/mod.rs), [`effect_testing::TestClock`](../crates/effect_testing/src/lib.rs), and Proposal 0004's `Effectful`, `?Sized` trait `#[service]` support, `#[layer]`, and `FifoScheduler`.
- **What is missing:**
  - No `effect_stream` crate, no `Chunk<A>` type for guaranteed non-empty stream batches, no `Pull`/`Take`/`Channel`/`Sink`/`Stream`/`SubscriptionRef`, and no `RcRef`, `RcMap`, or `ExecutionPlan`.
  - No `tokio::io::AsyncRead`/`AsyncWrite` or `futures_core::Stream` bridges.

## Proposed solution

Introduce `crates/effect_stream/` (`#![forbid(unsafe_code)]`), projecting Effect 4.1.7's pull-based streaming architecture onto `effect_std` and `effect_rt`, alongside `RcRef`, `RcMap`, and `ExecutionPlan` in `effect_std` and facade re-exports in `core_effect`.

```rust
use core_effect::prelude::*;
use core_effect::stream::{Sink, Stream};

#[effect_fn(requires(Logger))]
fn sum_positive(inputs: Vec<i64>) -> Effect<i64, std::convert::Infallible, R> {
    let total = yield_!(
        Stream::from_iter(inputs)
            .filter(|n| *n > 0)
            .map(|n| n * 2)
            .tap(|n| Logger::info(format!("emitting {n}")))
            .take(10)
            .run(Sink::sum())
    );
    Ok(total)
}
```

Representative lifecycle behavior:

```text
Stream::acquire_release(open_file, close_file)
  .flat_map(read_chunks)
  .take(2)
  .run_collect()
  → pulls only enough chunks for 2 items, stops pulling, and runs `close_file`
    uninterruptibly before `run_collect()` returns.

Stream::from_iter([1, 2, 3, 4, 5])
  .run(Sink::take(2).flat_map(|first| Sink::collect().map(move |rest| (first, rest))))
  → ([1, 2], [3, 4, 5])  (leftovers from the first chunk pass intact to the second sink)
```

## Detailed design

### Affected workspace files

- [`Cargo.toml`](../Cargo.toml): add `"crates/effect_stream"` to `[workspace.members]` and `effect_stream = { version = "0.0.0", path = "crates/effect_stream" }` to `[workspace.dependencies]`; add optional workspace dependencies `futures-core = "0.3"` and `futures-sink = "0.3"` (behind `effect_stream`'s additive `futures` feature).
- [`knope.toml`](../knope.toml): add independent `[packages.effect_stream]` with `crates/effect_stream/Cargo.toml`, root `Cargo.toml`, `Cargo.lock`, and `crates/effect_stream/CHANGELOG.md`.
- [`crates/effect_std/src/lib.rs`](../crates/effect_std/src/lib.rs) and [`crates/effect_std/src/prelude.rs`](../crates/effect_std/src/prelude.rs): add `RcRef`, `RcMap`, `RcMapError`, `RcMapOptions`, and `ExecutionPlan` (plus `Effect::with_execution_plan` and `references::CurrentExecutionPlanMetadata`).
- `crates/effect_stream/` (new crate): `Cargo.toml`, `README.md`, `CHANGELOG.md`, `src/` (`chunk`, `pull`, `take`, `channel`, `sink`, `stream`, `subscription_ref`, `interop`), and integration tests under `tests/`.
- [`crates/core_effect/Cargo.toml`](../crates/core_effect/Cargo.toml) and [`crates/core_effect/src/lib.rs`](../crates/core_effect/src/lib.rs): re-export `effect_stream` as `core_effect::stream` behind the `stream` feature (default vs opt-in subject to [Open questions](#open-questions)).
- [`consumer/Cargo.toml`](../consumer/Cargo.toml), [`consumer/tests/`](../consumer/tests/), [`mise.toml`](../mise.toml), and [`.agents/commit-scopes`](../.agents/commit-scopes): package and test `effect_stream` and `core_effect`'s `stream` feature from outside, and register the `stream` commit scope.
- `guides/streaming.md` (new guide): document pull-based streaming, scopes, backpressure, `Sink` leftovers, `SubscriptionRef`, and Tokio interop.

---

### 1. Core Prerequisites in `effect_std`

#### `RcRef<A, E = Infallible>` and `RcMap<K, A, E = Infallible>`

Scoped, reference-counted shared resources matching `effect@4.1.7` (`RcRef.ts`, `RcMap.ts`), built cleanly over `effect_std`'s `CloseableScope`, `Deferred`, `Effect::uninterruptible_mask`, `Effect::sleep`, and `Fiber` with zero `unsafe` code:

- **`RcRef::make(acquire: impl Effectful<Output = A, Error = E, Requirements = R>, idle_time_to_live: Option<Duration>) -> ScopedEffect<RcRef<A, E>, Infallible, R>`**
  - Accepts any `Effectful` (both `Effect` and `ScopedEffect`) without requiring manual `.scoped()` conversion; captures the environment `R` at creation time and binds its lifetime to the enclosing `Scope`.
  - `get(&self) -> ScopedEffect<A, E>`: lazily acquires on first active caller, deduplicates concurrent callers via `Deferred`, increments the reference count, and registers a finalizer in the caller's `Scope` to decrement the count. When the count hits zero, releases the entry's child scope immediately (or forks a daemon TTL timer fiber when `idle_time_to_live` is set, cancelling the timer if a new caller arrives before expiry).
  - `invalidate(&self) -> Effect<()>`: detaches the current entry so the next `get` re-acquires; releases the detached entry once its active borrowers' scopes close.
  - When the `RcRef`'s owning scope closes, all active/idle resources are released immediately and subsequent `get` calls fail with `Cause::interrupt(None)`.
  - Requires `A: Clone + Send + Sync + 'static` and `E: Clone + Send + Sync + 'static` (shared across concurrent borrowers, matching Proposal 0001's `Layer` failure rule).
- **`RcMap::make(lookup, options)`** (`RcMapOptions { capacity: Option<usize>, idle_time_to_live: Option<Duration> }`):
  - Same reference-counted lifecycle per key `K: Eq + Hash + Clone + Send + Sync + 'static`, accepting a lookup returning any `impl Effectful<Output = A, Error = E, Requirements = R>`.
  - Enforces `capacity` without evicting idle entries; exceeding capacity fails with `RcMapError::ExceededCapacity` (`#[non_exhaustive]`, implementing `Display` and `std::error::Error` per Proposal 0004).
  - Exposes `get(&self, key: K) -> ScopedEffect<A, RcMapError<E>>`, `get_option`, `contains_key`, `keys`, `touch`, and `invalidate` (using `contains_key` rather than `has`, matching Proposal 0004's collection conventions).

#### `ExecutionPlan`

Ordered fallback execution policy matching `effect@4.1.7` (`ExecutionPlan.ts`):

- **`ExecutionPlan<Provides, In, E, R>`** (`#[must_use]`) composed from one or more `ExecutionStep`s, each carrying a `Layer` (including `#[layer]` bundles) or `Context` to provide for that step, optional `attempts: usize`, optional `schedule: Schedule`, and optional `while_error: Fn(&In) -> Effect<bool, ...>`.
- **`ExecutionPlanMetadata`** (`attempt`, `step_index`) stored in `references::CurrentExecutionPlanMetadata`.
- **`ExecutionPlanEvent<E>`** (`AttemptStart`, `AttemptSuccess`, `AttemptFailure(Cause<E>)`) for optional `on_event` observation.
- **`Effect::with_execution_plan`** and **`Stream::with_execution_plan`**, trying steps in order and resetting per-step schedules as Effect 4.1.7 specifies. `with_execution_plan` lives on `Effect` (not `ScopedEffect` / general `Effectful`) so resources acquired during failed attempts cannot silently leak into an outer scope; callers needing per-attempt scoped resources wrap them with `Effect::scoped`.

---

### 2. Core Data Types in `effect_stream`

#### `Chunk<A>` (Non-empty batch)

- `pub struct Chunk<A>` wraps a guaranteed non-empty `Vec<A>` (preserving `Send + Sync + Unpin` when `A` is, zero-overhead conversion to/from `Vec<A>`).
- Mirrors Effect 4's `NonEmptyReadonlyArray<A>` chunk invariant at the type level: a pulled chunk is statically guaranteed to contain at least one element (`first(&self) -> &A`, `last(&self) -> &A`, `len(&self) -> usize` ≥ 1, `is_empty(&self) -> bool` always returning `false`, `as_slice(&self) -> &[A]`, `split_at`, `into_vec`, `Deref<Target = [A]>`, `IntoIterator`).
- `DEFAULT_CHUNK_SIZE: usize = 4096` (matching `Channel.DefaultChunkSize`).

#### `PullError<E, Done = ()>` and `Pull<A, E = Infallible, Done = (), R = NoRequirements>`

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PullError<E, Done = ()> {
    /// Upstream failed with a typed error.
    Fail(E),
    /// Upstream ended gracefully with its terminal value.
    Done(Done),
}

pub type Pull<A, E = Infallible, Done = (), R = NoRequirements> =
    Effect<A, PullError<E, Done>, R>;
```

- `PullError<E, Done>` implements `Display` and `std::error::Error` (when `E: Display` / `std::error::Error`, matching Proposal 0004's error-trait contract for `QueueError`).
- Using a type alias over `Effect` preserves Effect 4's `Pull extends Effect` property: `Pull` automatically implements Proposal 0004's `Effectful<Scope = Unscoped>`, so callers can `yield_!(pull)` directly inside `effect!` blocks and apply every `Effectful` combinator without wrapper conversions.
- Module `effect_stream::pull` provides `done(value)`, `fail(error)`, `catch_done`, `match_effect`, `is_done_cause`, `done_exit_from_cause`, and `from_queue_take` (bridging `effect_std::QueueError` into `PullError`).

#### `Take<A, E = Infallible, Done = ()>`

```rust
#[derive(Debug, Clone)]
pub enum Take<A, E = Infallible, Done = ()> {
    /// A non-empty chunk of emitted elements.
    Chunk(Chunk<A>),
    /// Graceful completion with its terminal value.
    End(Done),
    /// Failure (typed failure, defect, or interruption).
    Fail(Cause<E>),
}
```

- Bridges pull streams across `Queue<Take<A, E, Done>>` and `PubSub<Take<A, E, Done>>` (`Take::from_pull`, `Take::to_pull`, `Take::from_exit`, `Take::is_chunk`, `Take::is_end`, `Take::is_fail`).

---

### 3. `Channel`, `Sink`, `Stream`, and `SubscriptionRef`

> **Proposal 0004 alignment:** `Channel`, `Sink`, and `Stream` are `#[must_use]` lazy multi-item pipeline descriptions and stay outside `Effectful` (just as Proposal 0004 keeps `Layer` and `Schedule` outside `Effectful`). Their effect-accepting constructors and combinators accept `impl Effectful` where appropriate, and their `provide_service` methods take `S: Service + ?Sized` (with `S::Value`) so trait-based `#[service]`s backed by `Arc<dyn Trait>` work identically to `Effect::provide_service`.

#### `Channel<OutElem, OutErr = Infallible, OutDone = (), InElem = (), InErr = Infallible, InDone = (), R = NoRequirements>`

- Internal representation matches Effect 4's scoped pull transformer: `Arc<dyn Fn(Pull<InElem, InErr, InDone>, Scope) -> Effect<Pull<OutElem, OutErr, OutDone, R>, Infallible, R> + Send + Sync>` (where transform-setup errors are folded into a failing `Pull`, matching `Channel.ts:327-328`).
- Constructors & combinators: `from_transform`, `from_transform_bracket`, `from_pull`, `transform_pull`, `empty`, `never`, `succeed`, `end`, `fail`, `fail_cause`, `from_effect`, `from_iter`, `from_queue`, `from_pubsub`, `acquire_use_release`, `suspend`, `pipe_to`, `map`, `map_effect`, `map_done`, `map_error`, `flat_map`, `concat`, `catch_cause`, `ensuring`, `on_exit`, `provide_service`, `provide`, `to_pull`, `run_collect`, `run_drain`.
- Uses child `CloseableScope`s inside `from_transform_bracket` and `pipe_to` so piping `a.pipe_to(b)` automatically releases upstream's resources when `b` finishes early.

#### `Sink<A, In, L = Infallible, E = Infallible, R = NoRequirements>`

- Internal representation matches Effect 4 (`Sink.ts:69`): `Arc<dyn Fn(Pull<Chunk<In>, Infallible, ()>, Scope) -> Effect<SinkEnd<A, L>, E, R> + Send + Sync>` where `pub struct SinkEnd<A, L = Infallible> { value: A, leftover: Option<Chunk<L>> }` (with accessors `value()`, `leftover()`, `into_parts()`).
- **Leftover contract:** When a sink stops mid-chunk (e.g. `Sink::take(2)` on a 5-element chunk `[1, 2, 3, 4, 5]`), it returns `SinkEnd { value: vec![1, 2], leftover: Some(chunk![3, 4, 5]) }`. `Sink::flat_map` feeds the leftover chunk to the next sink before pulling again from upstream; `Sink::ignore_leftover` discards it.
- Full core surface:
  - Constructors: `from_transform`, `from_effect`, `from_effect_end`, `succeed`, `sync`, `suspend`, `fail`, `fail_cause`, `die`, `never`, `drain`, `collect`, `collect_n`, `take`, `take_while`, `take_until`, `head`, `last`, `find`, `find_effect`, `count`, `sum`, `fold`, `fold_chunk`, `fold_until`, `reduce`, `reduce_while`, `reduce_effect`, `every`, `some`, `for_each`, `for_each_chunk`, `for_each_while`, `from_queue`, `from_pubsub`.
  - Combinators: `map`, `map_effect`, `map_error`, `map_input`, `map_input_effect`, `map_input_chunk`, `map_leftover`, `ignore_leftover`, `flat_map`, `or` (eager fallback sink), `or_else` (lazy fallback closure), `catch_cause`, `ensuring`, `on_exit`, `with_duration`, `timed`, `provide_service`, `provide`.

#### `Stream<A, E = Infallible, R = NoRequirements>`

- Wraps `Channel<Chunk<A>, E, (), (), Infallible, (), R>`.
- **Resource & finalization guarantees (matching `Stream.ts:12-28`):**
  - `run`, `run_collect`, `run_drain`, `run_fold`, `run_for_each`, `run_head`, `run_last`, `run_count`, `run_sum` allocate a `CloseableScope`, pull until `Done` or failure, and close the scope uninterruptibly before returning.
  - `to_pull(&self) -> ScopedEffect<Pull<Chunk<A>, E, ()>, Infallible, R>` binds stream finalizers to the caller's `Scope`.
  - `ensuring`, `on_exit`, `acquire_release`, `scoped`, and `finalizer` run uninterruptibly in LIFO order when the stream finishes or when its scope closes on early stop/interruption.
  - `to_queue` and `to_pubsub` fork a supervised producer fiber in the caller's `Scope` that runs the stream in its own inner scope, releasing stream resources as soon as the stream ends.
- **Operator families:**
  - **Constructors:** `empty`, `never`, `succeed`, `make`, `from_iter`, `from_chunk`, `from_chunks`, `range`, `iterate`, `unfold`, `unfold_effect`, `unfold_chunk`, `unfold_chunk_effect`, `from_effect`, `from_effect_option`, `suspend`, `unwrap`, `unwrap_scoped`, `scoped`, `acquire_release`, `finalizer`, `fail`, `fail_cause`, `die`, `from_pull`, `from_channel`, `from_queue`, `from_pubsub`, `from_schedule`, `tick`, `repeat_effect`, `repeat_effect_option`, `callback` (bounded/unbounded push emitter with `QueueStrategy` backpressure and scope finalizer registration).
  - **Transformations:** `map`, `map_chunks`, `map_effect`, `map_effect_par` (bounded `Concurrency`, ordered & unordered), `map_accum`, `map_accum_effect`, `scan`, `scan_effect`, `flat_map` (`Concurrency`, `buffer_size`, `switch`), `flatten`, `filter`, `filter_map`, `filter_effect`, `filter_map_effect`, `tap`, `tap_chunks`, `tap_error`, `changes`, `changes_with`, `rechunk`, `grouped`, `grouped_within` (uses `Clock` / `TestClock`), `split_lines`, `decode_utf8`, `encode_utf8`.
  - **Slicing & piping:** `take`, `take_while`, `take_until`, `take_right`, `drop`, `drop_while`, `drop_until`, `drop_right`, `peel`, `via` (`Channel`), `transduce` (`Sink`).
  - **Combining & concurrency:** `concat`, `concat_all`, `merge`, `merge_all`, `merge_with`, `zip`, `zip_with`, `zip_latest`, `zip_with_index`, `interleave`, `broadcast`, `broadcast_dynamic`, `share` (uses `RcRef`), `buffer`, `buffer_chunks`, `group_by_key` (uses `RcMap`), `partition`, `throttle`, `debounce`, `schedule`, `spaced`, `timeout`, `halt_when`, `interrupt_when`.
  - **Error handling & retry:** `map_error`, `map_error_cause`, `catch`, `catch_cause`, `or` (eager fallback stream), `or_else` (lazy fallback closure), `or_else_if_empty` (lazy fallback closure), `retry`, `with_execution_plan`, `ensuring`, `on_exit`, `on_done`.
  - **Environment:** `provide_service`, `provide`, `provide_context`, `widen`.
  - **Consumption:** `run`, `run_collect`, `run_drain`, `run_fold`, `run_fold_effect`, `run_for_each`, `run_head`, `run_last`, `run_count`, `run_sum`, `to_pull`, `to_queue`, `to_pubsub`.

#### `SubscriptionRef<A>`

- Lives in `effect_stream` (since `changes(&self) -> Stream<A>` returns a `Stream`).
- Backed by `Arc<Mutex<A>>` + `PubSub<A>` + 1-permit `Semaphore` (matching `SubscriptionRef.ts:116-166`).
- Operations: `new` (synchronous constructor, matching Proposal 0004's `::new` vs `::make` rule—never `make_unsafe`), `make` (effectful constructor returning `Effect<SubscriptionRef<A>>`), `get`, `set`, `set_and_get`, `get_and_set`, `update`, `update_and_get`, `get_and_update`, `update_effect`, `update_and_get_effect`, `modify`, `modify_effect`, `changes(&self) -> Stream<A>`.
- Atomic snapshot invariant: subscribing to `changes()` acquires the 1-permit semaphore, subscribes to the `PubSub`, reads the current value `v0`, and releases the semaphore, ensuring every subscriber observes `v0` followed by every subsequent update with zero missed or reordered updates.

---

### 4. Tokio and `futures` Ecosystem Interop

- **Always available (Tokio-first, minimal features `tokio/io-util` + `tokio/sync`):**
  - `Stream::from_async_read(reader: impl AsyncRead + Send + Unpin + 'static, chunk_size: usize) -> Stream<u8, std::io::Error>` (note: element type `u8` vs `Bytes` subject to [Open questions](#open-questions)).
  - `Sink::from_async_write(writer: impl AsyncWrite + Send + Unpin + 'static) -> Sink<(), u8, Infallible, std::io::Error>` (flushes on completion).
  - `Stream::from_mpsc(rx: tokio::sync::mpsc::Receiver<A>) -> Stream<A>` and `Stream::from_broadcast(rx: tokio::sync::broadcast::Receiver<A>) -> Stream<A, tokio::sync::broadcast::error::RecvError>`.
- **Behind additive feature `futures` (`dep:futures-core`, `dep:futures-sink`):**
  - `Stream::from_futures_stream<S>(factory: impl Fn() -> S + Send + Sync + 'static)` (factory preserves `Stream` reusability; `from_futures_stream_once` for single-use streams).
  - `Stream::to_futures_stream(&self) -> ScopedEffect<impl futures_core::Stream<Item = Result<A, Cause<E>>> + Send + Unpin, Infallible, R>` (backed by a scoped fiber + bounded channel so dropping the Rust `Stream` interrupts the producer fiber cleanly via scope closure or explicit drop signal).
  - `Sink::from_futures_sink`.

---

### 5. Deviation Ledger (Rust vs. Effect 4.1.7 TypeScript)

| Area                                                  | Effect 4.1.7 (TypeScript)                                                            | Rust Projection (`effect_stream`)                                                                                                                                                                                                                                 | Reason                                                                        |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| **`Pull` termination encoding**                       | `Effect<A, E \| Cause.Done<Done>, R>` union error type.                              | `Effect<A, PullError<E, Done>, R>` enum (`Fail(E) \| Done(Done)`).                                                                                                                                                                                                | Rust has no anonymous union types; mirrors `effect_std::QueueError`.          |
| **Chunk representation**                              | `NonEmptyReadonlyArray<A>` JS arrays.                                                | `Chunk<A>` wrapping guaranteed non-empty `Vec<A>`.                                                                                                                                                                                                                | Zero-cost contiguous Rust slice `&[A]` with compile-time non-empty invariant. |
| **Ownership & `Clone` bounds**                        | GC values clone freely across operators (`succeed`, `broadcast`, `SubscriptionRef`). | Single-consumer operators (`map`, `filter`, `flat_map`, `from_iter`, `from_async_read`) require only `A: Send + 'static`; multi-consumer or repeatable-value constructors (`succeed`, `broadcast`, `share`, `SubscriptionRef`, `RcRef`, `RcMap`) require `Clone`. | Preserves Rust's affine ownership for non-`Clone` handles and buffers.        |
| **Web Streams (`ReadableStream` / `WritableStream`)** | Built into `Channel.ts` / `Stream.ts` / `Sink.ts`.                                   | Replaced by Tokio `AsyncRead` / `AsyncWrite` / `mpsc` / `broadcast` and optional `futures-core::Stream` / `futures-sink::Sink`.                                                                                                                                   | Tokio-first Rust ecosystem; Web Streams are browser/Node JS APIs.             |
| **Pipe & dual dispatch**                              | `Stream.pipe(Stream.map(...))` with runtime `dual`.                                  | Fluent Rust method chaining (`stream.map(...).filter(...)`).                                                                                                                                                                                                      | Idiomatic Rust; consistent with Proposal 0001.                                |
| **Single-use external sources**                       | JS iterators / `ReadableStream` captured directly.                                   | Reusable constructors take factories (`Fn() -> Iter`); explicit `*_once` constructors (`from_mpsc`, `from_async_read`) document single-run behavior clearly.                                                                                                      | Prevents silent empty second runs on moved Rust iterators/receivers.          |

## Acceptance criteria

- [ ] **`effect_std` prerequisites:** `RcRef`, `RcMap` (including capacity limit and `TestClock`-verified idle TTL), and `ExecutionPlan` (`Effect::with_execution_plan` + metadata/events) implemented and tested against `effect@4.1.7` behavior.
- [ ] **`effect_stream` core engine:** `Chunk`, `Pull`/`PullError`, `Take`, `Channel`, `Sink` (including leftover propagation across `flat_map` and `transduce`), `Stream` (all operator families above), and `SubscriptionRef` (atomic snapshot + ordered updates) implemented with `#![forbid(unsafe_code)]`.
- [ ] **Scoping, interruption, and virtual-time parity:** Integration tests verify LIFO finalization on normal completion, error, defect, early downstream `take`, and external interruption; concurrent operators (`merge`, `flat_map` with bounded `Concurrency`, `broadcast`, `group_by_key`) verify backpressure and zero leaked fibers (including deterministic turn-order tests under `FifoScheduler` / `TestExecutor`); time operators (`tick`, `spaced`, `throttle`, `debounce`, `grouped_within`, `timeout`) pass deterministically under `TestClock` with zero wall-clock sleeps.
- [ ] **Tokio & `futures` interop:** Round-trip tests verify `AsyncRead`/`AsyncWrite`, `mpsc`/`broadcast`, and `--features futures` (`futures_core::Stream` / `futures_sink::Sink`) including cancellation cleanup.
- [ ] **Runnable preview example:** `crates/effect_stream/examples/stream_preview.rs` builds and runs cleanly via `cargo run -p effect_stream --example stream_preview` (and exercises the public API through `core_effect`) per `corescript/evolution/policies/workbench-preview.md`.
- [ ] **Packaging, facade, and consumer contract:** `mise run check` passes with both default and `--features futures` / `core_effect` feature combinations, `consumer/tests/` exercises `effect_stream` and `core_effect::stream` from unpacked `.crate` archives (including auto-trait assertions for `Send + Sync + Unpin`), and `guides/streaming.md` is added.

## Compatibility

No compatibility impact on existing public APIs. Adding `RcRef`, `RcMap`, and `ExecutionPlan` to `effect_std` is strictly additive (`minor`), `effect_stream` is a new crate, and the `stream` feature on `core_effect` is additive.

## Implications on adoption

- Unblocks future `effect_platform` / `effect_platform_tokio` (`FileSystem::stream`/`sink`/`watch`, `Stdio`, `ChildProcessSpawner`) and `effect_sql` (`Statement::stream`) proposals, which in turn unblock `effect_cli` and the `agent-cli` migration.
- Narrow libraries needing only core `Effect` pay zero compile-time cost for `effect_stream` if they depend on `effect_std` directly (or on `core_effect` without the `stream` feature if opt-in).
- Adds `tokio/io-util` inside `effect_stream` (no new external crate beyond existing workspace `tokio`), and optional `futures-core` / `futures-sink` behind the additive `futures` feature.
- Reversibility: fully reversible before `0.1.0` publication.

## Scope

- Add `RcRef`, `RcMap`, `RcMapError`, `RcMapOptions`, and `ExecutionPlan` (plus `Effect::with_execution_plan`) to `effect_std`.
- Create `crates/effect_stream/` implementing `Chunk`, `Pull`/`PullError`, `Take`, `Channel`, `Sink`, `Stream`, `SubscriptionRef`, Tokio interop, and optional `futures` feature.
- Wire `effect_stream` into [`Cargo.toml`](../Cargo.toml), [`knope.toml`](../knope.toml), [`crates/core_effect/`](../crates/core_effect/), [`consumer/`](../consumer/), [`mise.toml`](../mise.toml), and [`.agents/commit-scopes`](../.agents/commit-scopes).
- Add behavioral test suites ported from `effect@4.1.7` (`Stream.test.ts`, `Sink.test.ts`, `Channel.test.ts`, `Pull.test.ts`, `SubscriptionRef.test.ts`, `RcRef.test.ts`, `RcMap.test.ts`, `ExecutionPlan.test.ts`), `trybuild` requirement tests, external `consumer/tests/`, and `guides/streaming.md`.

### Out of scope

- **STM streaming (`TxSubscriptionRef`, `TxQueue`)** — requires an STM transaction journal in `effect_rt` (`Effect.tx`), which is deferred to a separate proposal.
- **`ChannelSchema` / schema-coupled stream codecs (`effect/encoding` NDJSON/CSV/MsgPack)** — belongs in a follow-up once both `effect_stream` and `effect_schema` exist.
- **Platform streams (`FileSystem`, `Stdio`, `ChildProcess`)** — belong in a future `effect_platform` proposal built on `effect_stream`.
- **HTTP / WebSocket / gRPC streaming** — deferred to future networking crates.

## Preview

- Artifact: a runnable example program (`crates/effect_stream/examples/stream_preview.rs`, runnable with `cargo run -p effect_stream --example stream_preview` and also exercised through `core_effect`) written against the newly implemented `effect_stream` API. It demonstrates end-to-end pull-based streaming: `Stream::acquire_release` cleanup on early `take`, chunked transformations and bounded concurrent `map_effect_par`, `Sink` composition with leftover propagation, `SubscriptionRef` live updates, `RcMap` keyed resource sharing, and `Stream::from_async_read` / `Sink::from_async_write` I/O.
- Reason: for a library crate, reading and running a real example program written in the new public API is the fastest, most realistic way for a human reviewer to evaluate ergonomics, type inference, error handling, and runtime behavior alongside `mise run consumer` and `mise run doc`.

## Policies and decisions checked

- [`policies/README.md`](../policies/README.md) — checked; no local repository policies exist yet.
- `corescript/evolution/policies/workbench-preview.md` — checked; `## Preview` and `## Acceptance criteria` require a checked-in, public-API-only runnable example program.
- [`decisions/README.md`](../decisions/README.md) — checked; no active decisions exist yet.
- Proposal `0004` (`rust-api-alignment`, [PR #4](https://github.com/corescript/core-effect-rs/pull/4)) — checked; aligned on unprefixed `effect_rt` types, `::new`/`::make`/`*_sync` naming, `contains_key`, `or`/`or_else`, `#[must_use]`, `Display + std::error::Error`, `Effectful`, and `?Sized` trait `#[service]` support.
- [`VISION.md`](../VISION.md) — checked; directly fulfills `effect_stream` in _Beyond the minimum_ and all five design principles.
- [`AGENTS.md`](../AGENTS.md) — checked; maintains `#![forbid(unsafe_code)]`, per-crate Knope versioning, `consumer/` external contract tests, MIT licensing, and `mise run check`.

## Future directions

- **Platform & SQL integration:** `FileSystem::stream`/`sink`/`watch`, `Stdio`, `ChildProcessSpawner`, and `SqlClient::stream` built directly on `effect_stream`.
- **Shared cross-runtime conformance (`corescript/core-effect-conformance`):** Adding a language-neutral `scenarios/stream/` suite verified against `effect@4.1.7` and executed by `core-effect-ts`, `core-effect-swift`, and `core-effect-rs`.
- **Streaming codecs (`effect_encoding` / `ChannelSchema`):** Combining `effect_stream` with `effect_schema` for typed NDJSON / framed message streams.

## Alternatives considered

- **Wrapping `futures::Stream` / `tokio_stream::Stream` as the primary abstraction instead of Effect 4's `Pull`/`Channel`/`Sink`:** Avoids implementing chunked pull combinators, but loses typed `Requirements` (`R`), `Cause<E>` defect vs typed-failure vs interruption distinction, asynchronous `Scope` finalization on early stop, and `Sink` leftover propagation. Providing `futures` interop as an additive bridge on top of native Effect 4 pull semantics gives both Effect guarantees and Rust ecosystem compatibility.
- **Porting Effect 3's bespoke `Channel` opcode VM into `effect_rt`:** Unnecessary complexity. Effect 4 replaced the `Channel` VM with scoped `Pull` transformers precisely so streaming reuses `Effect`'s existing trampoline, scopes, and interruption masks without duplicating runtime semantics.
- **Putting `Stream`/`Sink`/`Channel` directly inside `effect_std`:** Bloats `effect_std` (upstream streaming is ~24,500 lines of TypeScript) and forces every minimal `effect_std` user to compile streaming combinators and `tokio/io-util`. A dedicated `effect_stream` crate exposed through `core_effect` honors [VISION.md](../VISION.md)'s _Narrow, composable `effect_*` crates_ principle.
- **Shipping `effect_platform` without stream methods first and deferring `effect_stream`:** Only additive if platform services are concrete structs rather than user-implementable traits, and still leaves `Stdio` (`stdin`/`stdout`/`stderr`) and `ChildProcess` incomplete. Building `effect_stream` first avoids partial platform contracts.

## Open questions

- [NEEDS CLARIFICATION: Should `core_effect` expose `effect_stream` behind an opt-in `stream` feature (matching `testing`) or enable `stream` by default in `core_effect`?]
- [NEEDS CLARIFICATION: For byte-oriented streams (`AsyncRead`/`AsyncWrite` interop and future `effect_platform` `FileSystem`/`Stdio`/`ChildProcess`), should the element type be `Stream<u8, E, R>` (where each pulled `Chunk<u8>` is already a contiguous `Vec<u8>` with zero extra dependencies) or `Stream<bytes::Bytes, E, R>` (adding a `bytes` dependency for zero-copy ref-counted slice sharing across `broadcast`/`PubSub` and `hyper`/`tokio-util` interop)?]
- [NEEDS CLARIFICATION: Should `RcRef`, `RcMap`, and `ExecutionPlan` live in `effect_std` (recommended, since `Effect::with_execution_plan` and future `LayerMap`/`LayerRef` use them without depending on streaming) or stay inside `effect_stream`?]
- [NEEDS CLARIFICATION: Should Proposal 0002 wire a Rust test runner for `github:corescript/core-effect-conformance` (and contribute a `scenarios/stream/` family verified against `effect@4.1.7`), or verify Proposal 0002 with ported Rust unit/integration tests first and integrate `core-effect-conformance` in a dedicated cross-crate conformance proposal once the conformance suite's schema stabilizes?]
