# effect_macros

Procedural macros for `effect_std` in the `core-effect-rs` workspace: `#[effect_fn]` for functions whose body is the body of the effect they return, `#[service]` for services, and `#[environment]` for environments built from one layer per service. They also power `effect_std`'s `effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `merge_layers!`, `provide_service!`, and `provide!`.

Import the macros through `effect_std` or `core_effect` (`use core_effect::prelude::*;`), which re-export them; the generated code finds whichever of the two your crate depends on.

## License

MIT. See [LICENSE](https://github.com/corescript/core-effect-rs/blob/main/LICENSE).
