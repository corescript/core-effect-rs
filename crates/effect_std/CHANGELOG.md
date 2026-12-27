## 0.1.0 (2026-12-27)

### Features

#### Add the typed Effect 4 API

`effect_std` projects Effect 4.1.7 onto Rust: `Effect<A, E, R>` and `ScopedEffect` with statically checked requirements (`Service`, `Has`, `ServiceWitness`); `Cause`, `Exit`, and `RunError`; fibers with `FiberSet`, `FiberMap`, and `FiberHandle`; `Scope` and `CloseableScope`; `Context` and references; memoized `Layer`s and `ManagedRuntime`; `Ref`, `SynchronizedRef`, `Deferred`, `Queue`, `PubSub`, `Semaphore`, `PartitionedSemaphore`, and `Latch`; `Schedule` with `retry` and `repeat`; logging, log spans, and tracing. It re-exports the authoring macros and forbids `unsafe` code.
