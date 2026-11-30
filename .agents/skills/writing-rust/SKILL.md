---
name: writing-rust
description: Use when writing, reviewing, or restructuring Rust in this library — adding or changing a public item, designing an error type, deciding whether a change is breaking, adding a dependency or feature, silencing a lint, writing a doctest, or changing what the published crate contains.
---

# Writing Rust

**Write Rust that makes the correct behavior easy to express, the incorrect behavior difficult to express, and the implemented behavior easy to verify.**

`references/rust-style-guide.md` is the full house guide. Load it for API design, ownership, errors and panics, traits and dispatch, metaprogramming, concurrency, unsafe and FFI, documentation, testing, performance, and dependencies. This file is only what is specific to a library published on crates.io.

## Layout

| Thing                                     | Where                                    |
| ----------------------------------------- | ---------------------------------------- |
| Public types, functions, errors           | `src/lib.rs` and its modules             |
| Rules about values                        | `#[cfg(test)] mod tests` beside the code |
| How a caller uses an item                 | A doctest in the item's `///` docs       |
| The public contract as downstream sees it | `consumer/tests/`                        |
| Metadata, `include`, MSRV, lints          | `Cargo.toml`                             |

The crate root re-exports what users name; keep modules private (`mod parse;`, `pub use parse::Slug;`) unless a module path is itself part of the API. One public path per item.

## The public API is a contract

Everything `pub` that a downstream path reaches is a semver promise. Before changing it, decide the change type for the change file:

| Change                                                                                                                                                                | Type               |
| --------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------ |
| Remove or rename a public item; change a signature; add a variant or field to an exhaustive type; add a required trait method; a type loses `Send`, `Sync` or `Unpin` | breaking (`major`) |
| Add an item, a variant to a `#[non_exhaustive]` enum, a defaulted trait method, an additive feature                                                                   | `minor`            |
| Fix behavior to match the documentation                                                                                                                               | `patch`            |

Cargo's [SemVer compatibility](https://doc.rust-lang.org/cargo/reference/semver.html) chapter is the reference for the cases in between. Raising `rust-version` is a deliberate decision: say so in the change file.

- Mark error enums and growable option structs `#[non_exhaustive]` from the first release; adding it later is itself breaking.
- Keep fields private and expose accessors. A public field can never gain an invariant.
- Implement the standard traits a user will expect (`Debug`, `Clone`, `PartialEq`/`Eq`, `Hash`, `Display`, `FromStr`, `From`/`TryFrom`, `AsRef`) whenever their semantics hold; adding one later is fine, removing one is breaking.
- Never expose a dependency's type in a public signature unless that dependency's major version is part of your contract; its breaking release becomes yours.
- `consumer/tests/` pins the contract: the auto traits, the error variants a caller matches, the conversions. Change a consumer test only together with the change file that announces the break.

## Errors and panics

- A library returns a concrete error type, never `anyhow` or `Box<dyn Error>`. Implement `Display` (one lowercase sentence, no trailing period) and `std::error::Error`, with `source()` returning the underlying cause.
- Make the error carry what a caller needs to react: which input, where, why. Callers match variants; they should never parse messages.
- No `unwrap`, `expect`, indexing, or arithmetic that can panic on caller-supplied data. A panic in a library is a crash in someone else's program; document any deliberate one under `# Panics`.
- Never print, log to stdout, or call `process::exit`. The application decides what to show.

## Documentation

- `missing_docs` is on: every public item has a `///` summary line. Add `# Errors` for every public function returning `Result` and `# Panics` for every one that can panic; Clippy enforces both.
- Prefer a runnable example to prose. Doctests run in `mise run test`; hide setup lines with `# `, and end fallible examples with `# Ok::<(), my_crate::Error>(())` rather than `unwrap()`.
- Link items with intra-doc links (``[`Slug::from_text`]``). `mise run doc` denies warnings, so a broken link fails the gate.
- The crate-level `//!` docs are the docs.rs front page; the README is the crates.io front page. Its Rust examples run as doctests too, so keep both current.

## Lints

`[lints]` in `Cargo.toml` sets the policy; Clippy and rustdoc run with `-D warnings`.

| Lint                                                  | Table     | Why it is on                                                          |
| ----------------------------------------------------- | --------- | --------------------------------------------------------------------- |
| `missing_docs`, `missing_debug_implementations`       | `rust`    | every public item is documented and debuggable                        |
| `unreachable_pub`                                     | `rust`    | a `pub` item no public path reaches is dead or a missing `pub(crate)` |
| `unsafe_code = "forbid"`                              | `rust`    | a promise to users; lifting it adds `undocumented_unsafe_blocks`      |
| `allow_attributes`, `allow_attributes_without_reason` | `clippy`  | makes the `#[expect]` policy below a check                            |
| `cast_possible_truncation`, `cast_sign_loss`          | `clippy`  | casts that silently lose data                                         |
| `missing_errors_doc`, `missing_panics_doc`            | `clippy`  | a public fallible or panicking function says when it does either      |
| `must_use_candidate`                                  | `clippy`  | ignoring a pure function's result is a caller bug                     |
| `missing_crate_level_docs`                            | `rustdoc` | the docs.rs front page exists                                         |

Silence a lint on the item, with a reason, using `#[expect]` — never `#[allow]`:

```rust
#[expect(clippy::cast_possible_truncation, reason = "the value is masked to 8 bits first")]
fn low_byte(word: u32) -> u8 {
    (word & 0xff) as u8
}
```

## Dependencies and features

- Prefer `std`. Each dependency becomes every user's dependency, compile time, and audit surface.
- Use the oldest version requirement that has what you need (`serde = "1"`, not `"1.0.219"`) so the user's resolver has room; `Cargo.lock` pins what the gate tests.
- Features are additive: enabling one never removes API or changes behavior another feature relies on. Name them for the capability (`serde`), and test each combination that compiles differently.
- `consumer/` resolves its dependencies afresh each run, as a new user would, so a dependency's semver break shows up there first.

## Formatting

`rustfmt.toml`: 100 columns, 4 spaces, Unix newlines, `use_small_heuristics = "Max"`. Stable rustfmt sorts imports within blank-line-separated groups but cannot create them, so write std, then external, then crate imports as separate groups by hand.

## Verification

```sh
mise run fmt        # in place; pass paths to format only those
mise run test       # unit tests and doctests
mise run doc        # rustdoc, warnings are errors
mise run consumer   # package, then lint and test consumer/ against the .crate contents
mise run check      # the gate: all of the above, Clippy over all targets, publish dry run, records
```

`hk check --all` runs `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`. Never substitute a weaker command for one of these, and never report a check as passing unless it ran.

## Anti-patterns — stop if you are about to

- Make something `pub` so a test can reach it; test through the public API or from inside the module.
- Change a consumer test so a change passes, or add `#[allow(...)]` to make a warning go away.
- `unwrap()` or `expect()` on anything a caller supplied.
- Return `String` or `Box<dyn Error>` as a library error.
- Add `.clone()`, `Arc`, `Mutex`, or `Box` to make a borrow error go away instead of deciding the ownership.
- Introduce a trait, builder, or feature with one implementation and no caller asking for a second.
- Reimplement something in `std`, or translate a class hierarchy from another language.
- Write a test that restates the implementation, or that asserts a constant against itself.
- Claim correctness because it compiled.
