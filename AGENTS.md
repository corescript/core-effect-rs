# CoreEffect for Rust

This project follows the Workbench process. Workbench loads from `.workbench`, a gitignored link that `mise install` restores: when `.workbench` is missing or dangling, the harness loads no Workbench content and tasks that call `workbench` fail, so run `mise install`.

This file holds only what is true of this project. The process itself comes from the Workbench package.

## Purpose and layout

`core-effect-rs` is a multi-crate Rust workspace projecting [Effect](https://effect.website) 4 onto Tokio-first Rust, structured in two layers: a low-level type-erased runtime crate (`effect_rt`) consumed by safe, idiomatic high-level crates (`effect_std`, `effect_macros`, `effect_testing`, and future `effect_*` extensions), plus the `core_effect` facade crate that re-exports them behind one dependency. Its public APIs, documentation, and packaged `.crate` files are its product: downstream crates depend on all three.

- `crates/effect_rt/`: low-level, type-erased Tokio-first fiber runtime engine. Owns execution semantics once: fiber lifecycle, interruption masks, scoped finalizers, context inheritance, layer memoization, and scheduling.
- `crates/effect_macros/`: procedural macros for ergonomic Effect authoring, service declarations, environments, and layer composition.
- `crates/effect_std/`: high-level, safe (`#![forbid(unsafe_code)]`), strongly typed Rust API projecting `effect_rt` with zero semantic duplication.
- `crates/effect_testing/`: deterministic testing utilities (`TestClock`, `TestExecutor`, `TestRandom`, `TestLogger`) built on `effect_rt` and `effect_std`.
- `crates/core_effect/`: the facade crate applications depend on. It re-exports `effect_std` at its root and as `core_effect::std`, `effect_rt` as `core_effect::rt`, `effect_macros` as `core_effect::macros`, a `core_effect::prelude`, and, behind the optional `testing` feature, `effect_testing` as `core_effect::testing`. It adds no behavior of its own.
- `consumer/`: a separate Cargo workspace that depends on the packaged crates as `mise run package` produces them (`target/crate/package/<crate>-<version>/`, the unpacked `.crate` archives) and tests the public APIs from outside, with and without the facade's `testing` feature. It is never published.
- `Cargo.toml` and `crates/*/Cargo.toml`: workspace metadata crates.io shows, each crate's own `version`, per-crate `include` allowlists (exactly which files are uploaded), `rust-version`, and the workspace lint policy.
- `knope.toml`, `.changeset/`, `crates/*/CHANGELOG.md`: versions and release notes. Each crate is its own Knope package, released independently and tagged `<crate>/v<version>`; Knope writes a crate's version into its `Cargo.toml`, its `[workspace.dependencies]` entry in the root `Cargo.toml`, and `Cargo.lock` together, and the prepare-release workflow then runs `mise run consumer:versions` to point `consumer/Cargo.toml` at the new versions.
- `.agents/skills/writing-rust/`: how to write and review Rust for this workspace. Load it before changing `crates/` or `consumer/`.

## Commands

- `mise run test`: unit tests and doctests across every workspace crate. `mise run doc`: rustdoc across the workspace with warnings denied.
- `mise run package`: build every workspace `.crate` into `target/crate/package/` and verify that the unpacked copies compile; `cargo package --workspace --list --allow-dirty` shows their files. It uses its own target directory: sharing `target/` with `test` would rebuild the same library units over the tests' copies.
- `mise run consumer`: package, then lint and test `consumer/` against the packaged crates, once with default features and once with `--features testing`. `consumer/` does not load in Cargo or rust-analyzer until this has run once for the current versions.
- `mise run publish:dry-run`: rehearse the workspace crates.io upload; needs the network, no credentials.
- `mise run publish`: the real upload of every crate whose version is not yet on crates.io, in dependency order, run by the release workflow under `varlock run`. Never run it yourself unless the owner asks for the first manual publish described in `README.md`.

## Platform rules and preview

- The public API of every crate is a semver contract. Removing or changing a public item, adding a variant to an exhaustive enum, adding a required trait method, or losing an auto trait (`Send`, `Sync`, `Unpin`) is a breaking change: record it with a `major` change file. Additive API is `minor`; fixes are `patch`. While a version is `0.x`, Knope follows Cargo's rules and shifts each type down one place: `major` bumps 0.1.0 to 0.2.0, and `minor` and `patch` bump it to 0.1.1. Raising `rust-version` is a deliberate decision the change file states.
- Each change file names the crates it changes: `workbench change-files create --package <crate>` once per affected crate. A change visible through the facade (anything `core_effect` re-exports) also gets a `core_effect` change file of the same type, so the facade's version tells its users what changed; a breaking change in a sub-crate is a breaking change of `core_effect`.
- A change to public behavior updates the consumer tests in `consumer/tests/` in the same commit. Never weaken one to make a change pass; a failing consumer test means downstream code breaks too.
- A file any crate reads at build time (`include_str!`, `include_bytes!`, a `build.rs`) must be added to `include` in that crate's `Cargo.toml`; `mise run package` fails until it is.
- Keep `effect_std`, `effect_macros`, `effect_testing`, and `core_effect` strictly `#![forbid(unsafe_code)]`. Any `unsafe` code introduced in `effect_rt` must carry a `// SAFETY:` comment proving its invariants.
- New dependencies need a reason; prefer `std` and `tokio`. Optional dependencies go behind additive features, and each feature combination must build.
- Preview every implementation with a checked-in runnable example written strictly against the public `core_effect` facade. `mise run cart-demo` runs the cart example; `mise run cart-demo:test` checks its domain effects with virtual time. Also run `mise run doc`, read `target/doc/core_effect/index.html` and `target/doc/effect_std/index.html`, and run `mise run consumer`. `mise run check` is the gate CI runs on Linux; CI also runs `test` and `consumer` on macOS and Windows.
- This repository is public and licensed under MIT (`LICENSE` at the repository root, `license = "MIT"` in `[workspace.package]`, `license.workspace = true` in every crate manifest, and `## License` in `README.md`). Never add a second `LICENSE` file in a crate directory or declare another license; `.github/workflows/workbench.yml` enforces this on every pull request.
