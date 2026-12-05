# core-effect-rs

An idiomatic, Tokio-first Rust projection of [Effect](https://effect.website) 4 organized as a two-layer Cargo workspace of independently versioned crates:

- **`core_effect`**: the facade crate applications depend on. `use core_effect::prelude::*;` imports the core types, traits, and macros; `core_effect::rt`, `core_effect::std`, and `core_effect::macros` reach the individual crates, and the optional `testing` feature adds `core_effect::testing`.
- **`effect_rt`**: low-level, type-erased fiber runtime engine owning fiber execution, interruption masks, scoped finalizers, context inheritance, layer memoization, and Tokio-first scheduling.
- **`effect_std`**: safe (`#![forbid(unsafe_code)]`), strongly typed Rust API (`Effect<A, E, R>`, `ScopedEffect`, `Cause`, `Exit`, `Fiber`, `Scope`, `Context`, `Layer`, `ManagedRuntime`, `Schedule`, and concurrency primitives) built over `effect_rt` with zero semantic duplication.
- **`effect_macros`**: procedural macros for ergonomic sequential Effect authoring, service declarations, environments, and layer composition (re-exported by `effect_std`).
- **`effect_testing`**: deterministic `TestClock`, `TestExecutor`, `TestRandom`, and `TestLogger` utilities for fast, reproducible async tests.

Libraries that want a minimal dependency graph can depend on `effect_std` or `effect_rt` directly instead of the facade.

> Status: under development; no version is published yet.

The minimum supported Rust version is the `rust-version` in [`Cargo.toml`](Cargo.toml).

## Getting started

[mise](https://mise.jdx.dev) installs the toolchain and runs every task; nothing else needs to be installed first.

```sh
mise trust && mise install   # Rust, Workbench, hk, dprint, Knope, Varlock, Beads
mise run setup               # crates, this machine's Beads replica, git hooks
mise run check               # the gate
```

| Task                       | What it does                                                                               |
| -------------------------- | ------------------------------------------------------------------------------------------ |
| `mise run test`            | Unit tests and doctests across every workspace crate                                       |
| `mise run doc`             | The rustdoc docs.rs will publish for every crate; warnings are errors                      |
| `mise run cart-demo`       | Run the public-facade cart application with scoped services and a FIFO worker              |
| `mise run cart-demo:test`  | Verify the cart domain effects with virtual time                                           |
| `mise run package`         | Build every `.crate` into `target/crate/package/` and verify that the unpacked copies work |
| `mise run consumer`        | Lint and test `consumer/`, a downstream crate, against the packaged workspace crates       |
| `mise run publish:dry-run` | Rehearse the workspace crates.io upload without credentials                                |
| `mise run fmt`             | Format in place (rustfmt, dprint); accepts paths                                           |
| `mise run check`           | The single blocking gate: all of the above plus Clippy, formatting, workflows, and records |
| `mise run status`          | Where the work stands: phase, next action, who acts                                        |

`mise tasks` lists all of them. The gate needs no credentials, but `publish:dry-run` reads the crates.io index, so it needs the network.

## Layout

| Path                                               | What it holds                                                                                 |
| -------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| `crates/core_effect/`                              | The facade crate: re-exports, `prelude`, and the optional `testing` feature                   |
| `crates/effect_rt/`                                | Low-level, type-erased fiber runtime engine                                                   |
| `crates/effect_macros/`                            | Procedural macros for authoring, services, environments, and layers                           |
| `crates/effect_std/`                               | Safe, strongly typed Effect 4 API over `effect_rt`                                            |
| `crates/effect_testing/`                           | Deterministic test clock, executor, random, and logger                                        |
| `consumer/`                                        | A separate crate that depends on the packaged workspace crates and tests their public APIs    |
| `Cargo.toml`                                       | Workspace members, shared package metadata, internal dependency versions, and the lint policy |
| `mise.toml`, `hk.pkl`                              | Tools, tasks, and git hooks                                                                   |
| `knope.toml`                                       | Per-crate versions, changelogs, and releases                                                  |
| `.github/workflows/`                               | CI (Linux gate; macOS and Windows tests), release preparation, and publishing                 |
| `.agents/skills/`                                  | Instructions for agents writing Rust here                                                     |
| `proposals/`, `decisions/`, `policies/`, `guides/` | The project's records                                                                         |

## Development process

This project follows the Workbench process. [`AGENTS.md`](AGENTS.md) is the operative contract for anyone, human or agent, working here; read it first. Work items live in [Beads](https://github.com/gastownhall/beads): `bd ready` shows what can be worked on now.

## Releasing

Knope owns each crate's version and changelog (`crates/<crate>/CHANGELOG.md`); every crate releases on its own. Every pull request adds a change file per crate it changes (`workbench change-files create --package <crate>`) or a `Release-Note: none` trailer. Each push to `main` refreshes one release pull request. Merging it reruns `mise run check` on the merged commit, publishes to crates.io, in dependency order, every crate whose version is not yet there, tags each released crate `<crate>/v<version>`, and creates a GitHub release per crate; a failed step stops everything after it. The release workflow runs only for the `release` branch of this repository, never a fork's.

A crate's first release is 0.1.0, whatever its change files say: until a crate has a release at or above the repository variable `RELEASE_VERSION` (0.1.0 when unset), the Prepare release workflow uses that variable as its next version. Set it to `1.0.0` to declare a stable release.

The workflow publishes with crates.io [trusted publishing](https://crates.io/docs/trusted-publishing), so the repository holds no crates.io token. crates.io only trusts a workflow for a crate that already exists, so the first version is published by hand:

1. Merge the first release pull request. The release workflow creates the GitHub releases and skips crates.io.
2. Create a crates.io API token with the `publish-new` scope and put it in a gitignored `.env.local` as `CARGO_REGISTRY_TOKEN=<token>`. From a clean checkout of the release commit (`git switch --detach core_effect/v<version>`), run `mise run publish`. Then delete `.env.local` and revoke the token.
3. On crates.io, open each published crate's **Settings → Trusted Publishing** (`effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, `core_effect`), choose **Add → GitHub**, and enter the repository owner (`corescript`), the repository name (`core-effect-rs`), and the workflow filename `release.yml`. Leave the environment empty unless you add one to the `publish` job.
4. In the GitHub repository, set the Actions variable `CRATES_IO_TRUSTED_PUBLISHING` to `true` (**Settings → Secrets and variables → Actions → Variables**). Later releases publish automatically. Once one has, you can restrict each crate to trusted publishing in its crates.io settings, which disables API-token publishing.

## License

MIT. See [LICENSE](LICENSE).
