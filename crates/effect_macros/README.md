# effect_macros

Procedural macros for `effect_std` in the `core-effect-rs` workspace: `#[effect_fn]` for functions whose body is the body of the effect they return, `#[service]` for services declared as traits, structs, or enums, `#[layer]` for named environments built from one layer per service, and `#[effect_test]` for tests that run an effect on `effect_testing`'s deterministic runtime. They also power `effect_std`'s `effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `merge_layers!`, `provide_service!`, and `provide!`.

Import the macros through `effect_std` or `core_effect` (`use core_effect::prelude::*;`), which re-export them, and `#[effect_test]` through `effect_testing` or `core_effect::testing`; the generated code finds whichever crate yours depends on.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
