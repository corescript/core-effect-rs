---
id: proposal.0003
title: Composable Schemas, Codecs, and JSON Schema for CoreEffect (`effect_schema`)
authors: [Mark Malstrom]
status: draft
pull-request: https://github.com/corescript/core-effect-rs/pull/3
issues: []
supersedes: []
---

# Composable Schemas, Codecs, and JSON Schema for CoreEffect (`effect_schema`)

## Summary

Add composable bidirectional codecs, structured validation issues, string-tree CLI/config decoding, Draft 2020-12 JSON Schema generation, and `DateTime`/`Redacted` support to `core-effect-rs` through a decoupled, `#![forbid(unsafe_code)]` `effect_schema` crate with `#[derive(EffectSchema)]` and optional `serde` interop aligned with Effect 4.1.7.

## Motivation

`core-effect-rs` currently has no schema, codec, or structured validation layer. That blocks every higher-level CLI, configuration, and persistence crate needed to migrate the `agent-cli` template onto `core_effect`:

1. **`effect_cli` and `Config` require Effect's schema model.** In `effect@4.1.7`, scalar CLI flags and arguments decode through `Schema.toCodecStringTree` + `decodeUnknownEffect` (`cli/Primitive.ts:130-137`), `Config.schema` (`Config.ts:870`) decodes structured configuration with schemas, and every `CliError` and `SqlError` reason is a `Schema.TaggedError`.
2. **`agent-cli` relies on schema-driven JSON contracts.** Its wire contract emits Draft 2020-12 JSON Schema documents per command and error type (`schema` discovery command), validates inputs with rich field-level diagnostics, enforces deterministic JSON key order on error documents (`errors_list_their_fields_in_contract_order`), and formats RFC 3339 UTC millisecond timestamps.
3. **`serde` + `schemars` alone cannot express Effect 4's codec semantics.** `serde::Deserialize` stops on the first failure with an unstructured string error, cannot run effectful or service-dependent transformations (`Effect<T, SchemaError, R>`), has no runtime inspectable AST for string-tree coercion (`"42"` → `42`, `"yes"` → `true`) or bidirectional encoding transforms, and cannot execute the language-neutral schema vectors in `corescript/core-effect-conformance`.

Current workaround: Rust applications combine `serde`, `serde_json`, `schemars`, `thiserror`, and hand-written validation functions, duplicating validation rules, JSON Schema metadata, CLI parsing coercions, and error formatting across four separate layers.

## Domain grounding

### Established context

- **Effect 4.1.7's Schema architecture** (direct source inspection at `Effect-TS/effect` commit `ddc5b589c6cb1e77b9e0ea6deaf8b9279b2d7050`, `packages/effect/src/`):
  - **Bidirectional codecs over an inspectable AST (`Schema.ts`, `SchemaAST.ts`):** Every schema pairs a runtime `AST` node (`Declaration`, `Null`, `Undefined`, `Void`, `Never`, `Unknown`, `Any`, `String`, `Number`, `Boolean`, `BigInt`, `Symbol`, `Literal`, `UniqueSymbol`, `ObjectKeyword`, `Enum`, `TemplateLiteral`, `Arrays`, `Objects`, `Union`, `Suspend`) with `annotations`, `checks` (`Filter` / `FilterGroup`), `encoding` links (`Transformation` / `Getter`), and optional decoding/encoding service requirements `(RD, RE)`.
  - **Structured 11-node issue tree (`SchemaIssue.ts:111-155`):**
    - 6 leaf nodes: `InvalidType`, `InvalidValue`, `MissingKey`, `UnexpectedKey`, `Forbidden`, `OneOf`.
    - 5 composite nodes: `Filter`, `Encoding`, `Pointer` (path segments), `Composite`, `AnyOf`.
    - Supports `errors: "first" | "all"`, `onExcessProperty: "ignore" | "error" | "preserve"`, `reportInput: boolean`, and pluggable formatters (`makeFormatterDefault`, tree formatting).
  - **Transformations and getters (`SchemaTransformation.ts`, `SchemaGetter.ts`):** Separate synchronous transforms (`transform`, `transformOptional`, `trim`, `toLowerCase`, `parseJson`, `snakeToCamel`) from effectful transforms (`transformEffect`, `transformOptionalEffect`, `checkEffect`, `withDefault`), returning `Forbidden` when an effectful transform is invoked synchronously.
  - **Codec projections (`Schema.ts:18059-18357`, `JsonSchema.ts`, `SchemaRepresentation.ts`):**
    - `toCodecJson`: projects a schema to its JSON wire representation.
    - `toCodecStringTree`: projects a schema to a `Tree<Option<String>>` codec that parses/formats scalars from strings (e.g. `BooleanLiterals`: `"true"|"yes"|"on"|"1"|"y"` ↔ `true`, numbers, integers, `DateTime`)—directly powering `effect/cli/Primitive.ts:130-137`.
    - `toJsonSchemaDocument` / `JsonSchema.ts`: emits Draft 2020-12 JSON Schema documents (`$schema`, `$defs`, `$ref`) and converts between Draft 2020-12, Draft-07, Draft-04, and OpenAPI 3.0/3.1.
  - **Companion types (`DateTime.ts`, `Redacted.ts`, `Brand.ts`):**
    - `DateTime`: `Utc | Zoned` absolute instant (`epochMilliseconds`) with optional `TimeZone` (`Offset` or `Named`), RFC 3339 / ISO 8601 parsing and formatting, comparisons, arithmetic, and `Clock`-backed `DateTime.now`.
    - `Redacted<A>`: wraps sensitive values with `<redacted>` output for display, debug, and JSON formatting, optional `label`, and explicit `.value()` recovery.
  - **Independence from `Stream`:** Direct grep over `packages/effect/src/Schema*.ts` and `JsonSchema.ts` confirms zero imports of `Stream`, `Sink`, `Channel`, or `Pull`, so Proposal 0003 is fully independent of Proposal 0002.
  - **Upstream test inventory (`packages/effect/test/schema/`):** 55 test files (~880 KB total across `Schema.test.ts`, `SchemaAST.test.ts`, `SchemaParser.test.ts`, `SchemaIssue.test.ts`, `SchemaGetter.test.ts`, `SchemaTransformation.test.ts`, `toCodec.test.ts`, `toJsonSchemaDocument.test.ts`, `jsonSchemaRoundTrip.test.ts`, `representation/`).
- **Architectural lessons from `core-effect-ts` (CS-0002) and `corescript/core-effect-conformance`:**
  - **Decoupled synchronous kernel:** CS-0002 separates data-only `SchemaAST` and a pure synchronous `Result<T, SchemaIssue>` parser from the `Effect` fiber runtime, with an additive Effectful adapter (`decodeEffect` / `encodeEffect`). In Rust, this translates cleanly to zero Tokio/runtime overhead on synchronous `decode_sync` / `encode_sync` / `is_valid` calls—even usable in purely synchronous crates without entering a Tokio runtime.
  - **Shared schema conformance vectors (`github:corescript/core-effect-conformance`):** The sibling `core-effect-ts` session has bootstrapped `corescript/core-effect-conformance`, whose `vectors/` directory is designed for language-neutral Schema conformance fixtures (JSON input → decoded value / encoded JSON / structured `SchemaIssue` kind and pointer path / Draft 2020-12 JSON Schema output), verified against `effect@4.1.7` (`oracle-effect-4`) and shared across `core-effect-ts`, `core-effect-swift`, and `core-effect-rs`.
- **`agent-cli` contract requirements** (from template research):
  - Deterministic field order in JSON error documents (`errors_list_their_fields_in_contract_order`).
  - `camelCase` and `kebab-case` wire naming for struct fields and enum variants.
  - Draft 2020-12 JSON Schema generation per command input/output and error document.
  - RFC 3339 millisecond UTC timestamps (currently produced with `jiff`).

### Relevant constraints and principles

- [VISION.md](../VISION.md) lists `effect_schema` under _Beyond the minimum_ ("Composable codecs, validation, JSON Schema generation, and `serde` interop aligned with Effect 4 `Schema`") and requires idiomatic Rust ergonomics, compile-time requirement safety, zero `unsafe` in high-level crates, and narrow composable crates behind `core_effect`.
- [AGENTS.md](../AGENTS.md) enforces `#![forbid(unsafe_code)]`, per-crate versioning in [`knope.toml`](../knope.toml), external verification in [`consumer/`](../consumer/Cargo.toml), MIT licensing, minimal justified dependencies (preferring `std` and additive optional features), and zero warnings under Clippy and rustdoc.
- **Rust type-system realities:**
  - Rust lacks structural object types and anonymous unions, so defining schemas for domain structs and tagged enums solely with nested tuple combinators is unergonomic. Pairing runtime combinators with `#[derive(EffectSchema)]` (and `#[derive(TaggedError)]`) gives idiomatic Rust declarations while still producing a real runtime `SchemaAst` and bidirectional codec.
  - Preserving struct field order in encoded JSON objects requires an order-preserving map representation (e.g., `Vec<(String, JsonValue)>` or `IndexMap`) rather than `HashMap` or `BTreeMap` (which reorders keys alphabetically).

### Quality bar

- Synchronous decoding/encoding (`decode_sync`, `encode_sync`, `is_valid`) executes purely in Rust without initializing a Tokio runtime or `effect_rt` fiber; invoking an effectful getter synchronously fails cleanly with `SchemaIssue::Forbidden`.
- Structured `SchemaIssue` trees (`First` and `All` error modes, excess-property policies `Ignore` / `Error` / `Preserve`, `Pointer` paths, custom check messages) match `effect@4.1.7` behavior, with Rust-specific departures documented in the [Deviation Ledger](#7-deviation-ledger-rust-vs-effect-417-typescript).
- Draft 2020-12 JSON Schema output validates against JSON Schema Draft 2020-12 and handles recursive schemas via `$defs` / `$ref`.
- `to_codec_string_tree` handles all scalar types, literals, booleans, integers, floats, `Option`, `Vec`, `DateTime`, and `Redacted` cleanly for `effect_cli` and `Config`.
- Zero `unsafe` code, zero warnings under `mise run check`, compile-fail tests for missing service requirements `RD`/`RE`, and external verification in `consumer/tests/`.

### Remaining uncertainty

- **Core architecture choice (Decision #2 from handoff):** Native Effect 4 Schema core + `#[derive(EffectSchema)]` + optional `serde` bridge (recommended here) vs. a thin wrapper over `serde` + `schemars` (see [Open questions](#open-questions)).
- **JSON & regex dependency policy:** Whether `effect_schema` depends on `serde` / `serde_json` / `regex` directly or keeps a zero-dependency core with additive features (see [Open questions](#open-questions)).
- **`DateTime` and `Redacted` placement and timezone backing:** `effect_std` vs. `effect_schema`, and whether `DateTime` wraps `jiff` or implements UTC + fixed offsets natively with optional IANA timezones (see [Open questions](#open-questions)).
- **`core_effect` facade feature default & derive macro crate placement** (see [Open questions](#open-questions)).
- **`corescript/core-effect-conformance` vector integration timing** (see [Open questions](#open-questions)).

## Existing baseline

Proposal 0001 implemented `effect_rt`, `effect_macros`, `effect_std`, `effect_testing`, and `core_effect` (with Proposal 0004 aligning naming, `Effectful`, `#[must_use]`, and unprefixed `effect_rt` types):

- **What already exists and should be preserved:**
  - [`effect_std::Effect<A, E, R>`](../crates/effect_std/src/effect/mod.rs), [`Cause<E>`](../crates/effect_std/src/cause.rs), [`Has<S>`](../crates/effect_std/src/requirements.rs), Proposal 0004's `Effectful` trait, and [`effect_macros`](../crates/effect_macros/src/lib.rs)'s `proc-macro-crate` crate-path resolution (which resolves paths cleanly whether the caller depends on `core_effect` or individual `effect_*` crates).
  - [`effect_rt::Clock`](../crates/effect_rt/src/clock.rs) and [`effect_testing::TestClock`](../crates/effect_testing/src/lib.rs), which `DateTime::now()` integrates with directly so timestamp generation is deterministic in tests.
- **What is missing:**
  - No `effect_schema` crate, no `Schema`/`Codec`/`SchemaAst`/`SchemaIssue`/`SchemaError`, no `StringTree` or `JsonSchema` projections, no `DateTime` or `Redacted`, and no `#[derive(EffectSchema)]` or `#[derive(TaggedError)]`.

## Proposed solution

Adopt **Approach A — a native, decoupled Effect 4 Schema core (`crates/effect_schema/`, `#![forbid(unsafe_code)]`) paired with ergonomic `#[derive(EffectSchema)]` / `#[derive(TaggedError)]` macros and an optional `serde` bridge**:

- **Pure synchronous kernel** (`decode_sync`, `encode_sync`, `is_valid`, `validate`) returning `Result<T, SchemaError>` with zero fiber/Tokio overhead.
- **Additive Effectful execution** (`decode_effect`, `encode_effect`) returning `Effect<T, SchemaError, R>` when decoding/encoding runs effects or requires services `R`.
- **Full Effect 4 runtime AST** (`SchemaAst`) powering `SchemaIssue` trees, `to_codec_json`, `to_codec_string_tree` (for `effect_cli` and `Config`), and `to_json_schema_document` (Draft 2020-12 + Draft-07/OpenAPI 3.1 conversions, preserving struct field declaration order for `agent-cli`).

```rust
use core_effect::prelude::*;
use core_effect::schema::{
    EffectSchema, HasSchema, JsonSchema, ParseOptions, Schema, SchemaError, StringTree,
};

#[derive(Debug, Clone, PartialEq, EffectSchema)]
#[schema(rename_all = "camelCase")]
pub struct CreateNote {
    /// Non-empty title for the note.
    #[schema(min_length = 1, max_length = 120, trimmed)]
    pub title: String,
    #[schema(default)]
    pub tags: Vec<String>,
}

// 1. Synchronous decoding with structured multi-error SchemaIssue trees (zero Tokio overhead)
let note: Result<CreateNote, SchemaError> =
    CreateNote::schema().decode_json_str(r#"{"title": "  "}"#, ParseOptions::all_errors());

// 2. Draft 2020-12 JSON Schema generation (for `agent-cli` discovery)
let doc = JsonSchema::from_schema(&CreateNote::schema());

// 3. String-tree decoding (for `effect_cli` flags/args and `Config`)
let port_schema = Schema::u16().check(Check::between(1, 65535));
let port: u16 = port_schema.to_codec_string_tree().decode_sync("8080")?;
```

Representative behavior:

```text
CreateNote::schema().decode_json_str(r#"{"title": "", "extra": 1}"#, ParseOptions::all_errors().strict_keys())
  → Err(SchemaError { issue: Composite([
      Pointer(["title"], Filter(MinLength(1))),
      Pointer(["extra"], UnexpectedKey),
    ]) })

Schema::u16().to_codec_string_tree().decode_sync("not-a-port")
  → Err(SchemaError { issue: Encoding(InvalidValue("expected u16 string")) })
```

## Detailed design

### Affected workspace files

- [`Cargo.toml`](../Cargo.toml): add `"crates/effect_schema"` (and, if separate, `"crates/effect_schema_macros"`) to `[workspace.members]` and `[workspace.dependencies]`.
- [`knope.toml`](../knope.toml): add independent `[packages.effect_schema]` (and macro crate if separate) with versioned files and changelog.
- [`crates/effect_std/src/lib.rs`](../crates/effect_std/src/lib.rs) (subject to [Open questions](#open-questions)): add `DateTime` (`Utc`, `Zoned`, `TimeZone`) and `Redacted<A>` if placed in `effect_std`, or expose them from `effect_schema`.
- `crates/effect_schema/` (new crate): `Cargo.toml`, `README.md`, `CHANGELOG.md`, `src/` (`ast`, `issue`, `error`, `check`, `getter`, `transformation`, `parser`, `value`, `schema`, `string_tree`, `json_schema`, `tagged_error`, `serde_bridge`, `datetime`, `redacted`), and integration tests under `tests/`.
- [`crates/effect_macros/src/lib.rs`](../crates/effect_macros/src/lib.rs) (or `crates/effect_schema_macros/`): add `#[derive(EffectSchema)]` and `#[derive(TaggedError)]`.
- [`crates/core_effect/Cargo.toml`](../crates/core_effect/Cargo.toml) and [`crates/core_effect/src/lib.rs`](../crates/core_effect/src/lib.rs): re-export `effect_schema` as `core_effect::schema` behind the `schema` feature (default vs opt-in subject to [Open questions](#open-questions)).
- [`consumer/Cargo.toml`](../consumer/Cargo.toml), [`consumer/tests/`](../consumer/tests/), [`mise.toml`](../mise.toml), and [`.agents/commit-scopes`](../.agents/commit-scopes): package and test `effect_schema` and `core_effect::schema` from outside, and register the `schema` commit scope.
- `guides/schemas.md` (new guide): document schema authoring, `#[derive(EffectSchema)]`, codecs/transformations, `SchemaIssue` formatting, `StringTree`, JSON Schema generation, and `serde` interop.

---

### 1. Core Value Model (`JsonValue` / `SchemaValue`)

To preserve deterministic field order (required by `agent-cli`'s wire contract and predictable JSON Schema generation) without coupling the public API to a third-party map crate:

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(JsonNumber), // i64 / u64 / finite f64
    String(String),
    Array(Vec<JsonValue>),
    Object(JsonObject), // order-preserving key-value map (unique keys, declaration order)
}
```

- `JsonObject` preserves insertion order (`Vec<(String, JsonValue)>` or `IndexMap` internally, private fields with `get`, `insert`, `iter`, `len`, `is_empty`, `contains_key`, `IntoIterator`) so serialized JSON objects always emit fields in schema declaration order.
- When `serde` / `serde_json` interop is enabled, lossless conversions `From<serde_json::Value>` / `TryFrom<JsonValue>` and `Serialize` / `Deserialize` are provided.

---

### 2. Runtime AST (`SchemaAst`) and Annotations

Immutable, `Arc`-shared runtime schema tree mirroring `effect@4.1.7`'s `SchemaAST.ts`:

- **Nodes (`AstKind`, `#[non_exhaustive]`):**
  - Primitives: `Null`, `Bool`, `String`, `Number`, `Integer { min, max }` (capturing Rust's `i8`..`i64`, `u8`..`u64`, `isize`, `usize` bounds directly in the AST and JSON Schema!), `Unknown`, `Never`.
  - Literals & Enums: `Literal(LiteralValue)` (`String | Bool | Int | Float`), `Union(Vec<SchemaAst>)` (including tagged/discriminated unions with discriminator metadata).
  - Structural: `Array { prefix_items, rest_item }` (covering both `Vec<T>` and fixed Rust tuples `(A, B, ...)`), `Object { properties: Vec<PropertySignature>, index_signatures: Vec<IndexSignature> }` (ordered properties with `is_optional`, `default`, `annotations`).
  - Recursion & Opaque: `Suspend(Arc<dyn Fn() -> SchemaAst + Send + Sync>)`, `Declaration { name, type_parameters, annotations }` (for nominal/opaque Rust types such as `DateTime`, `Redacted`, `Duration`, or custom types).
- **Attached metadata on every node:**
  - `Annotations`: `identifier`, `title`, `description`, `examples`, `default`, `deprecated`, `message` (custom error message), `json_schema_override`, `custom` key-value map.
  - `checks: Vec<Check>`: composable refinements (`Filter` and `FilterGroup`) with JSON Schema annotations so checks automatically project into JSON Schema keywords (`minLength`, `maxLength`, `pattern`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`, `minItems`, `maxItems`, `uniqueItems`, `format`).
  - `encoding: Vec<EncodingLink>`: chain of bidirectional `Transformation`s from encoded form to decoded form.

---

### 3. Structured Issues (`SchemaIssue`) and `SchemaError`

Direct projection of `effect@4.1.7`'s 11-node `SchemaIssue.ts` tree:

- **Leaf issues:**
  - `InvalidType { expected: SchemaAst, actual: Option<String>, input: Option<JsonValue> }`
  - `InvalidValue { message: Option<String>, input: Option<JsonValue> }`
  - `MissingKey { key: String }`
  - `UnexpectedKey { key: String, input: Option<JsonValue> }`
  - `Forbidden { message: String }` (emitted when an effectful getter/check runs synchronously or when encoding is forbidden)
  - `OneOf { matched_count: usize }`
- **Composite issues:**
  - `Filter { check: CheckInfo, issue: Box<SchemaIssue> }`
  - `Encoding { ast: SchemaAst, issue: Box<SchemaIssue> }`
  - `Pointer { path: Vec<PathSegment>, issue: Box<SchemaIssue> }` (`PathSegment::Key(String) | PathSegment::Index(usize)`)
  - `Composite { ast: SchemaAst, issues: Vec<SchemaIssue> }`
  - `AnyOf { ast: SchemaAst, issues: Vec<SchemaIssue> }`
- **`SchemaError`:** Concrete library error (`Debug + Clone + Display + std::error::Error`) wrapping `SchemaIssue`, with:
  - `issue(&self) -> &SchemaIssue`
  - `format_default(&self) -> String` (tree-formatted multi-line report matching `SchemaIssue.makeFormatterDefault`)
  - `to_leaf_entries(&self) -> Vec<IssueLeaf>` (flattened `(path, kind, message)` list for structured CLI JSON error responses).
- **`ParseOptions` (`#[non_exhaustive]`):**
  - `errors: ErrorMode` (`First` | `All`, default `First`)
  - `on_excess_property: ExcessPropertyPolicy` (`Ignore` | `Error` | `Preserve`, default `Ignore`)
  - `report_input: bool` (default `false`, preventing accidental secret leakage in error messages unless opted in).

---

### 4. `Schema<T, E, RD, RE>`, Transformations, and Checks

```rust
#[must_use]
pub struct Schema<T, E = JsonValue, RD = NoRequirements, RE = NoRequirements> {
    // Arc-shared AST + typed sync/effectful decode & encode runners
}
```

- `Schema` and `Check` builders carry `#[must_use]`. Like `Schedule` and `Layer` in Proposal 0004, `Schema` is a codec recipe rather than a single-value effect and stays outside `Effectful`, while its effectful hooks (`transform_effect`, `Check::effect`) accept `impl Effectful<Scope = Unscoped>`.
- **Trait `HasSchema`:**
  - `pub trait HasSchema: Sized + Send + Sync + 'static { fn schema() -> Schema<Self>; }`
  - Implemented for `()`, `bool`, `String`, `i8`/`i16`/`i32`/`i64`, `u8`/`u16`/`u32`/`u64`, `isize`/`usize`, `f32`/`f64`, `Option<T>`, `Vec<T>`, `BTreeMap<String, T>`, `(A, B)`..`(A, ..., H)`, `JsonValue`, `DateTime`, `Redacted<T>`, `std::time::Duration`, and user structs/enums via `#[derive(EffectSchema)]`.
- **Execution APIs (decoupled sync kernel + additive Effect adapter):**
  - Synchronous (available when `RD = NoRequirements` / `RE = NoRequirements`; zero Tokio/fiber usage):
    - `decode_sync(&self, input: E, options: ParseOptions) -> Result<T, SchemaError>`
    - `encode_sync(&self, value: &T, options: ParseOptions) -> Result<E, SchemaError>`
    - `decode_json_str(&self, json: &str, options: ParseOptions) -> Result<T, SchemaError>` (when `E = JsonValue`)
    - `encode_json_string(&self, value: &T, pretty: bool) -> Result<String, SchemaError>`
    - `is_valid(&self, input: &E) -> bool` (idiomatic Rust `is_*` predicate name for Effect 4's `Schema.is`)
  - Effectful (supports arbitrary `RD` / `RE` service requirements and async transformations):
    - `decode_effect(&self, input: E, options: ParseOptions) -> Effect<T, SchemaError, RD>`
    - `encode_effect(&self, value: T, options: ParseOptions) -> Effect<E, SchemaError, RE>`
- **Transformations & Getters (`SchemaGetter` / `SchemaTransformation`):**
  - `schema.decode_to(target, transformation)` / `schema.transform(decode_fn, encode_fn)` / `schema.transform_try(decode_result_fn, encode_result_fn)` / `schema.transform_effect(decode_effect_fn, encode_effect_fn)` (accepting `impl Effectful<Scope = Unscoped>`).
  - Built-in transformations: `from_json_string`, `number_from_string`, `int_from_string`, `boolean_from_string`, `datetime_from_iso_string`, `duration_from_millis`, `redacted`, `option_from_null_or`, `trimmed`, `lowercased`, `uppercased`, `brand::<Tag>()`.
- **Built-in Checks (`Check`, `#[must_use]`):**
  - Strings: `min_length`, `max_length`, `between_length`, `non_empty`, `trimmed`, `starts_with`, `ends_with`, `includes`, `ascii`, `uuid`, `ulid`, `base64`, `base64_url`, `hex`, `pattern` (regex).
  - Numbers: `greater_than`, `greater_than_or_equal`, `less_than`, `less_than_or_equal`, `between`, `positive`, `non_negative`, `negative`, `finite`, `multiple_of`, `int`.
  - Collections: `min_items`, `max_items`, `non_empty_items`, `unique_items`.
  - Custom: `Check::new(id, description, predicate)` (synchronous constructor, matching Proposal 0004's `::new` vs `::make` convention) and `Check::effect(id, description, effect_predicate)` (accepting `impl Effectful<Scope = Unscoped>`).

---

### 5. Codec Projections (`StringTree` and `JsonSchema`)

#### `StringTree` Codec (`to_codec_string_tree`)

Directly supports `effect_cli` (`Primitive.ts:130-137`) and `Config.schema`:

- `pub enum StringTree { Leaf(Option<String>), Array(Vec<StringTree>), Object(Vec<(String, StringTree)>) }`
- `schema.to_codec_string_tree() -> Schema<T, StringTree, RD, RE>`:
  - `String`: passthrough.
  - `bool`: recognizes Effect 4's `BooleanLiterals` (`"true"|"yes"|"on"|"1"|"y"` ↔ `true`; `"false"|"no"|"off"|"0"|"n"` ↔ `false`, case-insensitive option).
  - Integers / floats: strict base-10 string parsing with range checks (`u8`..`i64`, finite `f64`).
  - `DateTime`: RFC 3339 / ISO 8601 string parsing and formatting.
  - Literals, enums, `Option`, `Vec`, `Redacted`, and `Struct`s: recursive string-tree decoding/encoding.

#### Draft 2020-12 JSON Schema (`JsonSchema`)

Directly supports `agent-cli`'s `schema` command and OpenAPI/tooling export:

- `JsonSchema::from_schema(&schema) -> JsonSchemaDocument` (Draft 2020-12: `$schema: "https://json-schema.org/draft/2020-12/schema"`, root `JsonValue`, `$defs` map for named and recursive `Suspend` schemas via `$ref: "#/$defs/<Name>"`).
- Maps Rust integer bounds (`u16` → `{"type": "integer", "minimum": 0, "maximum": 65535}`), `Option<T>` (`anyOf: [T, {"type": "null"}]` or optional property), tagged enums (`oneOf`/`anyOf` with `const` tag), checks (`minLength`, `pattern`, `minimum`, etc.), and doc-comment `description` / `title` / `default` / `examples`.
- Preserves struct property order in `properties` and `required`.
- Dialect converters matching `JsonSchema.ts`: `to_draft_07`, `to_draft_04`, `to_openapi_3_1`.

---

### 6. Derive Macros & Companion Types (`#[derive(EffectSchema)]`, `#[derive(TaggedError)]`, `DateTime`, `Redacted`)

- **`#[derive(EffectSchema)]`:**
  - Works on structs (named and tuple/newtype) and enums (unit enums, internally tagged `#[schema(tag = "_tag")]`, adjacently tagged `#[schema(tag = "type", content = "data")]`, and untagged).
  - Extracts Rust `///` doc comments into `Annotations::description`, and defaults `Annotations::identifier` to the short Rust type name (`stringify!(#ident)`) so emitted JSON Schema `$defs`/`$ref` keys stay clean (in contrast to Proposal 0004's `<module_path>::<Name>` runtime service IDs), with `#[schema(identifier = "...")]` available as an explicit override.
  - Supports attributes: `#[schema(rename_all = "camelCase" | "snake_case" | "kebab-case" | "SCREAMING_SNAKE_CASE")]`, `#[schema(rename = "...")]`, `#[schema(identifier = "...")]`, `#[schema(default)]`, `#[schema(skip_none)]`, `#[schema(flatten)]`, `#[schema(min_length = ...)]`, `#[schema(max_length = ...)]`, `#[schema(pattern = "...")]`, `#[schema(with = "path::to::schema_fn")]`.
  - Uses `proc-macro-crate` (matching `effect_macros`) so generated code works via either `core_effect::schema` or direct `effect_schema`.
- **`#[derive(TaggedError)]`:**
  - Generates `HasSchema` with a literal discriminator tag (default `"_tag"` or configurable, matching `Schema.TaggedError`), `Display`, `std::error::Error`, and optional `exit_code` / `retryable` metadata traits for `effect_cli` / `run_main`.
- **`DateTime` and `Redacted<A>`:**
  - `DateTime`: `Utc` (absolute instant, RFC 3339 millisecond UTC formatting `YYYY-MM-DDTHH:MM:SS.sssZ` matching `agent-cli`'s exact format) and `Zoned` (`TimeZone::Offset(i32)` and optional `TimeZone::Named`), `DateTime::now() -> Effect<DateTime>` reading `Clock` / `TestClock`, comparisons, `distance`, and `Schema` codecs.
  - `Redacted<A>`: wraps `A` with `<redacted>` for `Debug` and `Display` (and `<redacted:label>` when labeled), `expose(&self) -> &A`, `into_inner(self) -> A`, and `Schema::redacted` which refuses accidental plain-text encoding unless explicitly permitted.
- **Optional `serde` bridge (`serde` feature):**
  - `Schema::from_serde<T: Serialize + DeserializeOwned>(ast: SchemaAst) -> Schema<T>` for incremental migration of existing `serde` types.
  - `SchemaSerialize` / `SchemaDeserialize` wrappers allowing any `effect_schema::Schema<T>` to plug into `serde` APIs.

---

### 7. Deviation Ledger (Rust vs. Effect 4.1.7 TypeScript)

| Area                                          | Effect 4.1.7 (TypeScript)                                                                         | Rust Projection (`effect_schema`)                                                                                                                                                          | Reason                                                                                               |
| --------------------------------------------- | ------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------- |
| **Struct & tagged-union authoring**           | Runtime `Schema.Struct({ ... })` + TypeScript `type` inference; `class ... extends Schema.Class`. | `#[derive(EffectSchema)]` and `#[derive(TaggedError)]` on native Rust structs/enums, plus runtime combinators (`Schema::object`, `Schema::union`).                                         | Rust is nominally typed and avoids keyword-dodging names (`struct_` → `object`, matching `AstKind`). |
| **Undefined vs. Null / Optionality**          | Distinguishes `undefined` (missing/optional) from `null`.                                         | Rust `Option<T>` represents nullable/optional values; missing object keys vs explicit `null` are distinguished at the property signature level (`optional_key` vs `null_or`).              | Idiomatic Rust `Option<T>` without introducing a separate `Undefined` type.                          |
| **Numeric types**                             | Single IEEE-754 `number` + `BigInt`.                                                              | Full Rust integer (`i8`..`i64`, `u8`..`u64`) and float (`f32`, `f64`) schemas with native range checks and JSON Schema `integer` bounds.                                                   | Rust's native numeric hierarchy prevents silent precision loss.                                      |
| **JIT runtime codegen (`SchemaJITCompiler`)** | Optional `new Function(...)` JIT compiler in JS.                                                  | Omitted (also omitted in `core-effect-ts` `DEV-001`); Rust compiles `#[derive(EffectSchema)]` codecs natively ahead of time with zero interpreter overhead.                                | Rust is AOT-compiled; no runtime JS codegen exists.                                                  |
| **Standard Schema v1 (`~standard`)**          | JS interoperability protocol (`StandardSchema.ts`).                                               | Replaced by optional Rust `serde` bridge (`serde` feature).                                                                                                                                | `serde` is Rust's ecosystem serialization protocol.                                                  |
| **Sync runtime decoupling & predicates**      | Upstream `Schema.ts` shares runtime code with `Effect`; exposes `Schema.is`.                      | Sync `decode_sync` / `encode_sync` / `is_valid` execute purely on `Result<T, SchemaError>` / `bool` with zero Tokio or `effect_rt` calls; `decode_effect` / `encode_effect` wrap `Effect`. | Matches CS-0002's zero-runtime sync kernel and Proposal 0004's Rust API Guidelines (`is_*` naming).  |

## Acceptance criteria

- [ ] **Decoupled sync + effectful schema engine:** `Schema`, `SchemaAst`, `SchemaIssue` (all 11 node kinds), `SchemaError`, `Check`, `Getter`, `Transformation`, and `ParseOptions` (`First`/`All`, excess-property policies, `report_input`) implemented with `#![forbid(unsafe_code)]`, proving sync decode/encode works outside any Tokio runtime and returns `SchemaIssue::Forbidden` for effectful transforms.
- [ ] **Codec projections:** `to_codec_json` (preserving struct field declaration order), `to_codec_string_tree` (covering all CLI/Config primitives), and `JsonSchema` (Draft 2020-12 with `$defs`/`$ref` recursion + Draft-07/OpenAPI 3.1 conversions) implemented and verified against `effect@4.1.7` expectations.
- [ ] **Ergonomic Rust derives & companion types:** `#[derive(EffectSchema)]` (structs, enums, tags, renames, doc descriptions, checks, defaults, recursive types), `#[derive(TaggedError)]`, `DateTime` (RFC 3339 ms UTC + `TestClock`-backed `DateTime::now()`), `Redacted<A>`, and optional `serde` bridge verified with unit, integration, and `trybuild` compile-fail tests (including unsatisfied `RD`/`RE` requirements).
- [ ] **Runnable preview example:** `crates/effect_schema/examples/schema_preview.rs` builds and runs cleanly via `cargo run -p effect_schema --example schema_preview` (and exercises the public API through `core_effect`) per `corescript/evolution/policies/workbench-preview.md`.
- [ ] **Packaging, facade, and consumer contract:** `mise run check` passes across all feature combinations (`default`, `--features serde`, `core_effect` features), `consumer/tests/` exercises `effect_schema` and `#[derive(EffectSchema)]` from unpacked `.crate` archives (both direct and via `core_effect`), and `guides/schemas.md` is added.

## Compatibility

No compatibility impact on existing public APIs. `effect_schema` is a new crate, any `DateTime`/`Redacted` additions to `effect_std` are strictly additive (`minor`), and the `schema` feature on `core_effect` is additive.

## Implications on adoption

- Unblocks future `Config` / `ConfigProvider`, `effect_cli` (`Primitive`, `Param::with_schema`, `CliError`, `CommandSpec` JSON Schema), and `effect_sql` (`SqlError`, `SqlSchema`, `SqlModel`) proposals, as well as `agent-cli`'s JSON Schema & wire-contract migration.
- Applications using `serde` today can adopt `effect_schema` incrementally via the `serde` bridge while new domain models use `#[derive(EffectSchema)]` directly.
- Reversibility: fully reversible before `0.1.0` publication.

## Scope

- Create `crates/effect_schema/` implementing `JsonValue`/`JsonObject`, `SchemaAst`, `SchemaIssue`, `SchemaError`, `ParseOptions`, `Check`, `Getter`, `Transformation`, `Schema`/`HasSchema`, decoupled sync & Effectful parsers, `StringTree` codec, Draft 2020-12 `JsonSchema` (plus Draft-07/Draft-04/OpenAPI 3.1 conversions), `TaggedError` support, and optional `serde` bridge.
- Implement `#[derive(EffectSchema)]` and `#[derive(TaggedError)]` (in `effect_macros` or `effect_schema_macros`, subject to [Open questions](#open-questions)).
- Implement `DateTime` and `Redacted<A>` (in `effect_std` or `effect_schema`, subject to [Open questions](#open-questions)).
- Wire the new crate(s) into [`Cargo.toml`](../Cargo.toml), [`knope.toml`](../knope.toml), [`crates/core_effect/`](../crates/core_effect/), [`consumer/`](../consumer/), [`mise.toml`](../mise.toml), and [`.agents/commit-scopes`](../.agents/commit-scopes).
- Add behavioral test suites ported from `effect@4.1.7` (`Schema.test.ts`, `SchemaIssue.test.ts`, `SchemaParser.test.ts`, `toCodec.test.ts`, `toJsonSchemaDocument.test.ts`, `DateTime.test.ts`, `Redacted.test.ts`), `trybuild` compile-fail tests, external `consumer/tests/`, and `guides/schemas.md`.

### Out of scope

- **Property-based testing (`Arbitrary` / `FastCheck`) and `TestSchema`** — deferred to a follow-up (or `effect_testing` extension) once core schemas stabilize.
- **Optics (`Optic`), `VariantSchema`, `JsonPatch` differ, and `Codegen` (`SchemaRepresentation` revivers)** — deferred to follow-up proposals; not needed by `effect_cli`, `Config`, `effect_sql`, or `agent-cli`.
- **Streamed schema codecs (`ChannelSchema`, `effect/encoding` NDJSON/MsgPack)** — deferred until both `effect_stream` and `effect_schema` are merged.
- **BigDecimal / arbitrary-precision math** — deferred unless a concrete consumer requires it.

## Preview

- Artifact: a runnable example program (`crates/effect_schema/examples/schema_preview.rs`, runnable with `cargo run -p effect_schema --example schema_preview` and also exercised through `core_effect`) written against the newly implemented `effect_schema` API. It defines a realistic `agent-cli`-style command input, receipt, and `#[derive(TaggedError)]` contract with `#[derive(EffectSchema)]`, runs synchronous `decode_sync` (showing both valid decoding and formatted multi-error `SchemaIssue` trees), decodes CLI-style flags through `to_codec_string_tree`, formats `DateTime` and `Redacted` values, and prints the emitted Draft 2020-12 JSON Schema and field-ordered JSON output.
- Reason: for a library crate, reading and running a real example program written in the new public API is the fastest, most realistic way for a human reviewer to evaluate authoring ergonomics, macro expansion, error formatting, and emitted schemas alongside `mise run consumer` and `mise run doc`.

## Policies and decisions checked

- [`policies/README.md`](../policies/README.md) — checked; no local repository policies exist yet.
- `corescript/evolution/policies/workbench-preview.md` — checked; `## Preview` and `## Acceptance criteria` require a checked-in, public-API-only runnable example program.
- [`decisions/README.md`](../decisions/README.md) — checked; no active decisions exist yet.
- Proposal `0004` (`rust-api-alignment`, [PR #4](https://github.com/corescript/core-effect-rs/pull/4)) — checked; aligned on `::new`/`::make`/`*_sync` naming, zero keyword-dodging names (`Schema::object`), `is_empty`/`contains_key`, `is_valid`, `#[must_use]`, `Display + std::error::Error`, and `Effectful` composition.
- [`VISION.md`](../VISION.md) — checked; directly fulfills `effect_schema` in _Beyond the minimum_ and all five design principles.
- [`AGENTS.md`](../AGENTS.md) — checked; maintains `#![forbid(unsafe_code)]`, per-crate Knope versioning, `consumer/` external contract tests, MIT licensing, minimal justified dependencies, and `mise run check`.

## Future directions

- **Shared cross-runtime conformance (`corescript/core-effect-conformance`):** Running `vectors/schema/` JSON decode/encode/`SchemaIssue`/JSON Schema vectors verified against `effect@4.1.7` directly in Rust CI alongside `core-effect-ts` and `core-effect-swift`.
- **Schema-driven `effect_cli`, `Config`, and `effect_sql`:** `Primitive` string-tree decoding, `Config::schema`, `CommandSpec` JSON Schema projection, and `SqlSchema`/`SqlModel`.
- **Arbitrary / proptest integration:** Generating `proptest` strategies from `SchemaAst` (the Rust counterpart of `Arbitrary` / `FastCheck`).

## Alternatives considered

- **Approach B — Thin wrapper over `serde` + `schemars`:** Reuses `agent-cli`'s existing derives and shrinks initial code size, but fails four load-bearing Effect 4 requirements: (1) `serde::Deserialize` stops at the first error with opaque strings and cannot produce structured multi-error `SchemaIssue` trees (`InvalidType`, `MissingKey`, `UnexpectedKey`, `Filter`, `Pointer`, `AnyOf`); (2) `serde` is strictly synchronous and cannot express effectful or service-requiring transformations (`Effect<T, SchemaError, R>`); (3) `serde`/`schemars` has no runtime `SchemaAst` for `toCodecStringTree` (required by `effect_cli` and `Config`) or bidirectional encoding codecs; and (4) `schemars` output cannot satisfy `corescript/core-effect-conformance`'s Effect 4.1.7 schema vectors. Keeping `serde` as an additive bridge on top of a native `effect_schema` core gives migration ergonomics without giving up Effect's codec model.
- **Approach C — Combinator-only native Schema without `#[derive(EffectSchema)]`:** Avoids proc-macro maintenance, but constructing Rust domain structs and tagged enums purely through nested combinators is verbose and error-prone in Rust's nominal type system. Combining runtime combinators with `#[derive(EffectSchema)]` provides idiomatic Rust ergonomics while preserving a real runtime AST.
- **Coupling sync decoding to `effect_rt` (running a fiber for every `decode_sync`):** Mirrors upstream `effect@4.1.7`'s original JS design, which `core-effect-ts` (CS-0002) deliberately decoupled because synchronous schema validation should never pay fiber/runtime overhead or require an async runtime. A pure synchronous `Result<T, SchemaError>` kernel with an additive `Effect` adapter is faster, simpler, and works in synchronous Rust codebases.

## Open questions

- [NEEDS CLARIFICATION: Confirm the core Schema architecture: Approach A (native Effect 4 Schema core + `#[derive(EffectSchema)]` + optional `serde` bridge, recommended here) vs. Approach B (a thin bridge over `serde` + `schemars`)?]
- [NEEDS CLARIFICATION: What dependency policy should `effect_schema` use for JSON and regex? Option 1: depend on `serde` + `serde_json` (plus optional `regex` for `Check::pattern`) directly as normal dependencies; Option 2: implement a small zero-dependency JSON parser/serializer in `effect_schema` and gate `serde` + `serde_json` behind an additive `serde` feature (default-on or opt-in)?]
- [NEEDS CLARIFICATION: Where should `DateTime` and `Redacted<A>` live — in `effect_std` (matching Effect 4's module layout so `Clock`, `Config`, and `CLI` can use them without depending on `effect_schema`) or in `effect_schema`? And for `DateTime`'s `TimeZone::Named`, should it wrap `jiff` (matching `agent-cli`), implement UTC + fixed offsets natively with `jiff` behind an additive `tz` feature, or defer IANA named zones?]
- [NEEDS CLARIFICATION: Should `core_effect` expose `effect_schema` behind an opt-in `schema` feature or enable it by default, and should `#[derive(EffectSchema)]` / `#[derive(TaggedError)]` live in `effect_macros` (behind a feature or always) or in a separate `effect_schema_macros` crate?]
- [NEEDS CLARIFICATION: Should Proposal 0003 wire a Rust test runner for `github:corescript/core-effect-conformance`'s `vectors/schema/` fixtures (and contribute any missing schema vectors verified against `effect@4.1.7`), or verify Proposal 0003 with ported Rust unit/integration tests first and integrate `core-effect-conformance` in a dedicated cross-crate conformance proposal once the conformance repo's vector schema stabilizes?]
