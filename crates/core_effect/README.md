# core_effect

The facade crate for [`core-effect-rs`](https://github.com/corescript/core-effect-rs): an idiomatic, Tokio-first Rust projection of [Effect](https://effect.website) 4 behind one dependency.

`core_effect` adds no behavior of its own. It re-exports the independently versioned `effect_*` crates:

| Path                   | Crate                                                                   |
| ---------------------- | ----------------------------------------------------------------------- |
| `core_effect`          | `effect_std`, the safe, strongly typed Effect API, at the crate root    |
| `core_effect::std`     | `effect_std`                                                            |
| `core_effect::rt`      | `effect_rt`, the low-level type-erased runtime                          |
| `core_effect::macros`  | `effect_macros`, the authoring and requirement macros                   |
| `core_effect::testing` | `effect_testing`, deterministic test utilities (`testing` feature only) |

Enable `testing` only where tests use it, so test utilities never enter production binaries:

```toml
[dependencies]
core_effect = "0.1"

[dev-dependencies]
core_effect = { version = "0.1", features = ["testing"] }
```

Libraries that want a minimal dependency graph can depend on `effect_std` or `effect_rt` directly.

Import `core_effect::prelude::*` for `Effectful`, trait services, resource scopes, and `Worker`. From the workspace checkout, run `mise run cart-demo` to exercise the public API in a cart application; `mise run cart-demo:test` checks its domain effects with virtual time.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
