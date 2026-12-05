---
id: guide.getting-started
title: Getting Started
---

# Getting Started

## What it does

`core_effect` brings [Effect](https://effect.website) 4 to Rust. An `Effect<A, E, R>` describes work that succeeds with an `A`, fails with an `E`, and requires the services `R`. Describing work does not run it, so the same effect can be retried, raced, timed out, run concurrently, or run with different services without changing the code that describes it. Failures are values in the type, and resources are released however an effect ends, including when it is interrupted.

The typed API is [`effect_std`](../crates/effect_std/src/lib.rs); its rustdoc states the precise behavior of every type and method. [`core_effect`](../crates/core_effect/src/lib.rs) re-exports it together with the authoring macros, so an application needs one dependency and one import.

## How to use it

1. Add the facade and Tokio to `Cargo.toml`:

   ```toml
   [dependencies]
   core_effect = "0.1"
   tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
   ```

2. Import the prelude with `use core_effect::prelude::*;`. It brings `Effectful`, the shared combinators for `Effect`, `ScopedEffect`, and custom effect types, together with the everyday types and macros into scope.

3. Describe work as ordinary Rust inside `effect! { … }`, or mark a function returning an `Effect` with `#[effect_fn]`. The body ends in `Ok(value)` or `Err(error)`. `yield_!(effect)` runs another effect and gives you its value; if that effect fails, the body stops there with its failure, the way `?` does. Loops, `match`, `?`, and borrows work as they do anywhere else.

4. Compose effects with methods: `map`, `flat_map`, `zip`, `catch`, `or_else`, `timeout`, `retry(schedule)`, `repeat(schedule)`, `fork_child`, and the collection runners `Effect::all` and `Effect::for_each`, which take a `Concurrency`.

5. Acquire resources with `Effect::acquire_release(acquire, release)` inside a `scoped! { … }` body, or with `Effect::acquire_use_release`. Release runs exactly once, in reverse order of acquisition, when the scope closes: on success, on failure, and on interruption.

6. Run the effect at the edge of the program. `effect.run().await` returns `Ok(value)`, or a `RunError`: `Fail(error)` for a typed failure, `Interrupted`, or `Defect(cause)` for a panic or another failure outside the type. `run_sync()` runs an effect that never waits on the calling thread, without a Tokio runtime.

## Worked example

Fetch the prices of several items four at a time, retrying a failed batch twice:

```rust
use std::time::Duration;

use core_effect::prelude::*;

#[derive(Debug, Clone, PartialEq)]
enum FetchError {
    NotFound(u32),
}

#[effect_fn("fetchPrice")]
fn fetch_price(item: u32) -> Effect<u32, FetchError> {
    if item == 0 {
        return Err(FetchError::NotFound(item));
    }
    yield_!(Effect::sleep(Duration::from_millis(10)));
    Ok(item * 100)
}

#[effect_fn]
fn total(items: Vec<u32>) -> Effect<u32, FetchError> {
    let prices = yield_!(Effect::for_each(items, fetch_price, Concurrency::Bounded(4)));
    Ok(prices.iter().sum())
}

#[tokio::main]
async fn main() {
    let program = total(vec![1, 2, 3]).retry(Schedule::recurs(2));
    assert_eq!(program.run().await.ok(), Some(600));

    let missing = total(vec![1, 0]).run().await;
    assert!(matches!(missing, Err(RunError::Fail(FetchError::NotFound(0)))));
}
```

`total(vec![1, 2, 3])` builds the effect without fetching anything; `run` fetches the three prices concurrently and succeeds with `600`. The second run fails with the typed `NotFound(0)`.

Run the checked-in cart application with `mise run cart-demo`. It uses trait services, scoped layers, retry, interruption cleanup, and a dedicated FIFO worker through the public facade. Its companion test uses virtual time.

For isolated execution, construct `Worker::new("cart-worker")?`, await `worker.run(effect)`, then await `worker.shutdown()`. Construction returns an `io::Error` if its thread or runtime cannot start. A worker runs fibers on one named OS thread, in FIFO ready order. Dropping a run future interrupts its fiber cooperatively, preserving uninterruptible cleanup. Shutdown stops admission, interrupts outstanding fibers, waits for their cleanup, and joins the thread without blocking the caller's executor.

Every external shutdown caller waits for the same completed thread join, including thread-local destruction. Calling `shutdown` on that Worker's own thread requests the stop and returns instead: waiting for its own thread to exit would deadlock, particularly in an uninterruptible effect. Its current fiber and finalizers can finish; an external shutdown call can then wait for the thread.

## Limits and edge cases

- An effect can run many times, so the variables an `effect!` body captures, and the parameters an `#[effect_fn]` body uses, are cloned at the start of each run: they must be `Clone + Send + Sync + 'static`. To call a captured closure, write `(f)(x)`; a name used only as `f(x)` is taken to be a function.
- Inside a body, await only effects, through `yield_!`. Awaiting another future directly is a defect (`RawAwaitInsideEffectGenDefect`); wrap the future with `Effect::from_future` instead.
- Bare `#[effect_fn]` adds a span named `concat!(module_path!(), "::", stringify!(function))`; pass an explicit string to override it or `no_span` to opt out. An attribute macro cannot discover an enclosing `impl` type, so a method's default span includes the module and method name but not the type name.
- Mixing scoped and unscoped computations with `Effectful` preserves the scope requirement. Use `Effect::scoped` to close that scope or `provide_scope` to bind it to an existing scope before running.
- `Effect::succeed(value)` clones its value for each run, so it needs `A: Clone`; `Effect::sync(|| value)` builds a fresh value each run and accepts any `A: Send + 'static`.
- Joining a `Fiber` moves its value out, so only one caller can join it. `fiber.into_shared()` gives a `SharedFiber` that many callers can join when the value and error are `Clone`.
- An effect's failure type is one Rust type. Combine the failures of different effects into an enum with `From` impls and `map_error`.
- `run` accepts only effects whose requirements are all provided; [Services and Layers](services-and-layers.md) explains how to provide them. [Testing Effects](testing-effects.md) explains how to test effects that sleep, draw random numbers, or log.
