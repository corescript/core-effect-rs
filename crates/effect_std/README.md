# effect_std

The safe, strongly typed Rust API of [`core-effect-rs`](https://github.com/corescript/core-effect-rs), an idiomatic, Tokio-first projection of [Effect](https://effect.website) 4.

An `Effect<A, E, R>` describes work that succeeds with an `A`, fails with an `E`, and requires the services `R`, which the compiler checks are provided before the effect can run. `effect_std` provides:

- `Effect` and `ScopedEffect`, sharing combinators through `Effectful`, with sequential authoring through `effect!`, `#[effect_fn]`, and `yield_!`;
- typed failures (`Cause`, `Exit`, `RunError`), interruption, and resource safety through scopes and finalizers;
- trait and value services, `#[layer]` environments, and memoized `Layer`s, with `ManagedRuntime::new` for running effects against them;
- fibers and supervision (`Fiber`, `FiberSet`, `FiberMap`, `FiberHandle`), concurrency primitives (`Ref`, `SynchronizedRef`, `Deferred`, `Queue`, `PubSub`, `Semaphore`, `Latch`), and `Schedule`-driven retry and repetition;
- logging, log spans, tracing, and isolated FIFO execution through `Worker`.

```rust
use effect_std::prelude::*;

#[service("example/Greeter")]
struct Greeter {
    greeting: &'static str,
}

#[effect_fn("greet", requires(Greeter))]
fn greet(name: &'static str) -> Effect<String, std::convert::Infallible, R> {
    let greeter = yield_!(Greeter);
    Ok(format!("{}, {name}", greeter.greeting))
}

let program = greet("Ada").provide(Greeter::layer(Greeter { greeting: "Hello" }));
assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada"));
```

It builds on [`effect_rt`](https://docs.rs/effect_rt), which owns every runtime semantic; this crate adds types and no behavior of its own, and forbids `unsafe` code. Applications usually depend on the [`core_effect`](https://docs.rs/core_effect) facade, which re-exports this crate. The [guides](https://github.com/corescript/core-effect-rs/tree/main/guides) walk through getting started, services and layers, and testing.

Import `effect_std::prelude::*` to use `Effectful` on built-in or custom computations. Mixed scoped and unscoped chains retain their scope requirement. Synchronous primitive constructors use `new`; effectful constructors use `make`; eager operations use `_sync`. Bare `#[service]` and `#[effect_fn]` derive module-qualified identifiers; `#[effect_fn(no_span)]` disables automatic tracing.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
