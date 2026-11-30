## 0.1.0 (2026-11-30)

### Features

#### Add the type-erased fiber runtime

`effect_rt` runs lazy, re-runnable effects (`RawEffect`) on a stack-safe trampoline over Tokio. It provides fibers with cooperative interruption and interruption masks, scopes whose finalizers run in reverse order however a scope closes, contexts of services and references that forked fibers inherit, layers memoized per `MemoMap`, keyed fiber supervision, erased concurrency primitives (deferred, latch, semaphores, queue, pubsub), and a replaceable clock, scheduler, and random generator.
