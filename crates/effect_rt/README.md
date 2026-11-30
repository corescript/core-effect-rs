# effect_rt

The low-level, type-erased fiber runtime of [`core-effect-rs`](https://github.com/corescript/core-effect-rs), an idiomatic, Tokio-first Rust projection of [Effect](https://effect.website) 4.

`effect_rt` owns execution semantics once, for every typed crate built on it:

- `RawEffect`, a lazy, re-runnable description of work, run by a stack-safe trampoline that yields to Tokio only at asynchronous boundaries;
- fibers (`RawFiber`) with cooperative interruption, interruption masks, parent–child supervision, and joins;
- scopes (`RawScope`) whose finalizers run in reverse order however a scope closes;
- contexts (`RawContext`) of services and references that forked fibers inherit;
- layers (`RawLayer`) memoized per `MemoMap`, and keyed fiber supervision (`RawFiberRegistry`);
- the clock, scheduler, and random generator effects use, each replaceable through the context.

Its values and failures are erased (`RawValue`, `RawCause`), so it knows nothing of Rust types beyond `Any`. Application code should depend on [`effect_std`](https://docs.rs/effect_std) or the [`core_effect`](https://docs.rs/core_effect) facade, which project this runtime onto the typed `Effect<A, E, R>` without adding behavior of their own. Reach for `effect_rt` directly to build another typed layer or to interoperate with erased effects.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
