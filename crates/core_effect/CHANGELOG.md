## 0.1.0 (2026-11-30)

### Features

#### Add the core_effect facade

`core_effect` re-exports `effect_std` at its root and as `core_effect::std`, `effect_rt` as `core_effect::rt`, `effect_macros` as `core_effect::macros`, and, with the `testing` feature, `effect_testing` as `core_effect::testing`, so applications depend on one crate and import `core_effect::prelude::*`.
