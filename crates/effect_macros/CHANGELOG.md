## 0.1.0 (2026-11-30)

### Features

#### Add the authoring and requirement macros

`#[effect_fn]`, `effect!`, `scoped!`, `scoped_effect!`, and `yield_!` write effects as ordinary Rust; `#[service]` and `#[environment]` declare services and environments; `merge_layers!`, `provide_service!`, and `provide!` combine and partially provide layers with compile-time checks; `#[effect_test]` turns a function returning an effect into a test.
