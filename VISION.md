---
title: A Vision for CoreEffect for Rust
updated: 2026-11-30
---

# A Vision for CoreEffect for Rust

## Introduction

`core-effect-rs` is a multi-crate Rust workspace projecting [Effect](https://effect.website) 4 onto idiomatic, Tokio-first Rust. It exists for Rust applications, CLIs, and libraries—including the Rust project templates (`agent-cli` and `cargo-package`)—that want Effect's unified programming model: typed errors, statically checked service requirements, structured concurrency with interruptible and uninterruptible regions, deterministic resource scopes, composable dependency layers, and virtual-time testing.

Companion repositories (`corescript/core-effect-swift` and `corescript/core-effect-ts`) serve as both human-authored Effect libraries and compile targets for CoreScript. CoreScript is not planned to target Rust, so `core-effect-rs` is governed independently in this repository rather than in `corescript/evolution`. Even without a compiler target, it preserves the same two-layer separation: a low-level, type-erased runtime crate (`effect_rt`) owns execution semantics once, while safe, idiomatic high-level crates (`effect_std`, `effect_macros`, `effect_testing`, and future `effect_*` extensions) wrap it without duplicating runtime behavior.

## Goals

- **Unified Effect architecture across languages.** A developer or agent moving between TypeScript (`core-effect-ts`), Swift (`core-effect-swift`), and Rust (`core-effect-rs`) encounters the same core concepts—`Effect`, `Cause`, `Exit`, `Fiber`, `Scope`, `Context`, `Layer`, `ManagedRuntime`, `Schedule`, and deterministic `TestClock`—with consistent behavioral semantics pinned to upstream Effect 4.
- **Static safety for all three Effect channels.** Success values, typed failures, and required services are checked at compile time in Rust so missing dependencies and unhandled domain errors fail during compilation rather than at runtime.
- **Zero-duplication two-layer design.** Every runtime semantic—fiber lifecycle, interruption masks, LIFO scope finalizers, context inheritance, `Layer` `MemoMap` sharing, and scheduling—lives once in `effect_rt`. High-level crates project those invariants into `#![forbid(unsafe_code)]`, ergonomic Rust APIs.
- **First-class Tokio citizenship.** Fibers, tasks, timers, cancellation, and task-local state integrate natively with Tokio so Effect-based Rust code composes smoothly with the existing Rust async ecosystem.
- **Ergonomic authoring without fighting Rust.** Procedural macros and native Rust idioms (`Result`, `Option`, `std::time::Duration`, `Send + Sync`, `?`, `Drop`) keep handwritten Effect code readable and idiomatic instead of transliterating TypeScript patterns literally.
- **Fast, deterministic tests.** Time-dependent and concurrent programs are tested deterministically with `TestClock` and `TestExecutor` in virtual time without wall-clock sleeps or flaky scheduling races.

## Minimum viable product

The minimum viable product is the initial Effect 4 core workspace—`effect_rt`, `effect_macros`, `effect_std`, and `effect_testing`, distributed together through the `core_effect` facade crate—achieving behavioral parity with `effect@4.1.7` core (matching `corescript/core-effect-swift`'s Proposal 0001 scope):

- Low-level type-erased Tokio-first fiber runtime (`effect_rt`) with stack-safe pure trampoline execution, `tokio::task_local!` fiber context propagation, interruption masks, structured supervision, scopes, and memoized layers.
- Safe, typed `effect_std` API covering `Effect<A, E, R>`, `ScopedEffect<A, E, R>`, `Cause<E>`, `Exit<A, E>`, `Fiber<A, E>`, `Scope`, `Context` (`Service` and `Reference`), `Layer<Out, E, In>`, `ManagedRuntime`, `Clock`, `Scheduler`, `Random`, `Logger`, `Schedule`, and concurrency primitives (`Ref`, `SynchronizedRef`, `Deferred`, `Queue`, `PubSub`, `Semaphore`, `Latch`, `FiberSet`, `FiberMap`, `FiberHandle`).
- Authoring and requirement macros (`effect_macros`) making sequential effect composition, service definitions, environments, and layer wiring concise and statically verified.
- Deterministic testing support (`effect_testing`) with `TestClock`, `TestExecutor`, `TestRandom`, `TestLogger`, and test runner helpers, verified against ported upstream Effect 4.1.7 behavioral tests and downstream packaged-crate consumer tests.

This foundation satisfies the `effect-rust` capability needed to migrate the Rust project templates (`agent-cli` and `cargo-package`) onto Effect.

## Design principles

- **Project the semantics, write idiomatic Rust** — Compatibility with Effect 4's runtime semantics is the default, while surface syntax embraces Rust's strengths (`Option`, `Result`, `Duration`, traits, `?`, `Drop`, method chaining, `tokio::task_local!`, and proc macros) rather than imitating TypeScript's `pipe`, `dual`, or custom `Option`/`Either` wrappers. Intentional departures are recorded in a Deviation Ledger.
- **Separate the engine from the surface** — Low-level erased execution machinery lives in `effect_rt`; high-level typed crates (`effect_std` and future `effect_*` crates) forbid `unsafe` code and wrap `effect_rt` without duplicating scheduling, interruption, or scoping logic. This mirrors `core`/`std` in Rust and keeps the door open if a future compiler or dynamic host ever targets `effect_rt` directly.
- **Make invalid programs uncompilable** — Running an effect with unsatisfied service requirements, providing incomplete layers, or yielding a scoped effect outside a scope must fail at compile time rather than panic or return a runtime missing-service error.
- **Tokio-first, never Tokio-leaking** — Build directly on Tokio's tasks, task-locals, and cancellation primitives for real-world performance and ecosystem interop, while ensuring Effect's interruption masks, uninterruptible finalizers, and `TestClock` virtual time are never silently bypassed.
- **Narrow, composable `effect_*` crates** — Keep `core-effect-rs` as the umbrella workspace and publish focused, independently versioned `effect_*` crates (`effect_rt`, `effect_std`, `effect_macros`, `effect_testing`, and future `effect_schema`, `effect_stream`, `effect_cli`, `effect_http`) so downstream packages pay only for what they use, while applications depend on the single `core_effect` facade and import `core_effect::prelude::*`.

## Beyond the minimum

- **`effect_stream`** — Pull-based `Stream`, `Sink`, and `Channel` built on `Cause::Done` and `effect_rt`, with bidirectional `futures::Stream` / `tokio_stream` interop.
- **`effect_schema`** — Composable codecs, validation, JSON Schema generation, and `serde` interop aligned with Effect 4 `Schema`.
- **`effect_cli` and platform layers** — Effect-native CLI argument parsing, structured terminal/JSON output, filesystem, process, HTTP (`reqwest`/`hyper`), and SQLite/SQL service layers tailored for `agent-cli` products.
- **CoreScript compiler interop** — If CoreScript ever adds a Rust backend, `effect_rt` can expose a state-machine generator contract (`CoreGenerator` equivalent) without changing `effect_std`.

## Non-goals

- **CoreScript language governance** — CoreScript's language specification and compiler target proposals live in `corescript/evolution`. Because CoreScript does not currently plan to target Rust, `core-effect-rs` evolves through its own `proposals/` directory without blocking or being blocked by compiler work.
- **Async runtime agnosticism in v1** — Supporting `async-std`, `smol`, and `no_std` from day one adds significant trait and boxing complexity across timers, task-locals, and supervision with no current consumer asking for it. `effect_rt` is Tokio-first; runtime abstraction can be revisited if a concrete non-Tokio target arises.
- **Reimplementing `std` data types** — Rust already has `Option`, `Result`, `std::time::Duration`, `Iterator`, and `Send`/`Sync`. Wrapping them in TypeScript-shaped clones harms ergonomics and ecosystem interop.

## Revision history

| Date       | Change                                                                           | Related proposal |
| ---------- | -------------------------------------------------------------------------------- | ---------------- |
| 2026-11-30 | Created this vision for the `core-effect-rs` multi-crate workspace baseline.     | N/A              |
| 2026-11-30 | Distributed the independently versioned crates through the `core_effect` facade. | proposal.0001    |
