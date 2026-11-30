---
id: guide.services-and-layers
title: Services and Layers
---

# Services and Layers

## What it does

An effect states the services it needs in its third type parameter, and the compiler checks that every one is provided before the effect can run. A function generic over `R: Has<CartStore> + Has<Audit>` needs both services in any order, and combines with other such functions without conversions. Layers describe how to build services, including services that hold resources and services that need other services. Each layer builds once per program however many effects share it, and its resources are released when the last of them finishes.

The precise contracts live in the rustdoc of [`Service` and `Has`](../crates/effect_std/src/requirements.rs), [`Layer`](../crates/effect_std/src/layer/mod.rs), [`ManagedRuntime`](../crates/effect_std/src/managed_runtime.rs), and the [macros](../crates/effect_macros/src/lib.rs).

## How to use it

1. Declare a service with `#[service("namespace/Name")]` on its struct. The attribute gives it a stable identifier and helpers: `Name::get()`, `Name::use_sync(f)`, and the layers `Name::layer(value)`, `Name::layer_effect(effect)`, and `Name::layer_scoped(scoped_effect)`.
2. Require it by writing effects generic over their environment: `fn load<R: Has<CartStore>>() -> Effect<Cart, Error, R>`, or `#[effect_fn(requires(CartStore))]` with `R` as the return type's third argument. Inside a body, `yield_!(CartStore)` gives an `Arc<CartStore>`.
3. Provide one service directly with `effect.provide_service(value)`, or provide a layer with `effect.provide(layer)`. A layer that needs other services gets them with `layer.provide(dependency)`.
4. Name the environment of an application with `#[environment] struct AppEnv(CartStore, Audit);`. Its generated `AppEnv::layer(cart_store_layer, audit_layer)` takes exactly one layer per service, in order, and builds them all; `merge_layers!(a, b)` does the same without a name.
5. Run effects that need the environment through a `ManagedRuntime`. It builds the layer on the first run, shares the services with every later run, and releases them when you call `dispose`.
6. To provide some services and leave the rest to the caller, use `provide_service!(Service => value, in: effect, remaining: [Other])` or `provide!(layer, in: effect, remaining: [Other])`.

## Worked example

```rust
use core_effect::prelude::*;

#[service("shop/CartStore")]
struct CartStore {
    carts: Vec<&'static str>,
}

#[service("shop/Audit")]
struct Audit {
    prefix: &'static str,
}

#[environment]
struct AppEnv(CartStore, Audit);

#[derive(Debug, Clone, PartialEq)]
enum CartError {
    NotFound(String),
}

#[effect_fn("loadCart", requires(CartStore, Audit))]
fn load_cart(id: String) -> Effect<String, CartError, R> {
    let (store, audit) = (yield_!(CartStore), yield_!(Audit));
    let cart = store.carts.iter().find(|cart| **cart == id);
    let cart = cart.ok_or_else(|| CartError::NotFound(id.clone()))?;
    Ok(format!("{}{cart}", audit.prefix))
}

#[tokio::main]
async fn main() {
    let layer: Layer<AppEnv> = AppEnv::layer(
        CartStore::layer(CartStore { carts: vec!["42"] }),
        Audit::layer(Audit { prefix: "cart " }),
    );
    let runtime = ManagedRuntime::make(layer);

    assert_eq!(runtime.run(load_cart("42".into())).await.ok().as_deref(), Some("cart 42"));
    let missing = runtime.run(load_cart("7".into())).await;
    assert!(matches!(missing, Err(RunError::Fail(CartError::NotFound(id))) if id == "7"));

    runtime.dispose().await;
}
```

Leaving out `Audit::layer(…)`, passing the layer of another service, or running `load_cart` with `Effect::run` before providing anything does not compile.

## Limits and edge cases

- A service is identified by its `ID` string. Two service types with the same identifier replace each other in an environment, and reading the replaced one dies with a type-mismatch defect; keep identifiers unique, for example with a namespace prefix.
- Layer failures may be seen by several effects that share the layer, so a layer's failure type must be `Clone`. `effect.provide(layer)` needs the layer's failure type to be the effect's; `provide_with_error` converts it with `From`.
- Sharing is per memo map. `Effect::provide` calls nested inside each other, and the runs of one `ManagedRuntime`, share layers. `Layer::fresh()` and `effect.provide_local(layer)` build anew instead.
- `ManagedRuntime::run` returns `RunError::Layer(cause)` when the layer fails to build, and every later run fails the same way. Runs after `dispose` fail with `RunError::Layer` too.
- `merge_layers!`, `provide_service!`, and `provide!` must see each service's type: write `Service => layer`, or a call such as `Service::layer(…)` the macro can read it from. An environment layer passed to `provide!` lists its services: `[CartStore, Audit] => layer`.
- `provide_service!` and `provide!` work on effects still generic over their environment. For an effect with a concrete environment, use `.provide_service` or `.provide`.
