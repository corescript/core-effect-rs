//! Procedural macros for `effect_std`: effect authoring, services, and layer composition.
//!
//! Use them through `effect_std` or `core_effect`, which re-export the attributes here and define
//! the function-like macros (`effect!`, `scoped!`, `scoped_effect!`, `yield_!`, `merge_layers!`,
//! `provide_service!`, `provide!`) on top of this crate. The code the attributes generate names
//! `effect_std` by the path the compiled crate depends on it under: `effect_std` itself, or
//! `core_effect::std` for crates that depend only on the facade.

#![forbid(unsafe_code)]

mod body;
mod captures;
mod effect_fn;
mod effect_test;
mod krate;
mod layer;
mod provide;
mod service;
mod yields;

use proc_macro::TokenStream;

/// Turns a function's body into the body of the `Effect` or `ScopedEffect` it returns.
///
/// The body is that of `effect!`, or of `scoped_effect!` when the function returns a
/// `ScopedEffect`: ordinary Rust ending in a `Result`, where `yield_!(effect)` runs an effect and
/// `yield_!(Service)` or `yield_!(dyn Service)` reads a service. Calling the function only builds
/// the effect.
///
/// The effect runs inside a span, which the fiber's `Tracer` observes and failures record, for an
/// `Effect` and a `ScopedEffect` alike:
///
/// - `#[effect_fn]` names the span after the function's path, computed at compile time as
///   `concat!(module_path!(), "::", "load_cart")`: `fn load_cart` in module `cart` of crate
///   `shop` runs in the span `"shop::cart::load_cart"`.
/// - `#[effect_fn("span_name")]` names the span `"span_name"`.
/// - `#[effect_fn(no_span)]` runs the effect without a span, for helpers on hot paths. Naming a
///   span and passing `no_span` together is a compile error.
///
/// An attribute sees only the function it is on, not the `impl` block around a method, so the
/// span a method derives leaves out its type: `CartController::load_cart` in module `cart` of
/// crate `shop` runs in `"shop::cart::load_cart"`. Name the span to include the type:
/// `#[effect_fn("CartController::load_cart")]`.
///
/// `requires(A, B)`, alone or after the span argument (`#[effect_fn(requires(A, B))]`,
/// `#[effect_fn("span_name", requires(A, B))]`, `#[effect_fn(no_span, requires(A, B))]`), bounds
/// the effect's environment — the third type argument of the return type, `R` in
/// `Effect<Cart, Error, R>` — by `Has<A> + Has<B>`, declaring it as a type parameter when the
/// function does not. A trait service is listed as its trait object: `requires(dyn CartStore)`.
///
/// The effect can run many times, so every parameter the body uses is cloned at the start of
/// each run: such parameters must be `Clone + Send + Sync + 'static`, and a `mut` parameter is
/// mutable within each run. A method may take `self` or `self: Arc<Self>`, cloned like a
/// parameter, or `&self`, in which case the body sees a clone of `*self` (so `Self: Clone`); it
/// may not take `&mut self`. Nested items in a method's body cannot use their own `self`.
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service]
/// struct CartStore {
///     carts: Vec<&'static str>,
/// }
///
/// #[derive(Debug, PartialEq)]
/// enum LoadCartError {
///     NotFound(String),
/// }
///
/// #[effect_fn(requires(CartStore))]
/// fn load_cart(id: String) -> Effect<&'static str, LoadCartError, R> {
///     let store: Arc<CartStore> = yield_!(CartStore);
///     store.carts.iter().copied().find(|cart| *cart == id).ok_or(LoadCartError::NotFound(id))
/// }
///
/// let store = || CartStore { carts: vec!["42"] };
/// assert_eq!(load_cart("42".into()).provide_service(store()).run_sync().ok(), Some("42"));
/// let missing = load_cart("7".into()).provide_service(store()).run_sync_exit();
/// let spans: Vec<String> = missing
///     .cause()
///     .map(|cause| cause.annotations().spans().map(String::from).collect())
///     .unwrap_or_default();
/// assert_eq!(spans, [concat!(module_path!(), "::load_cart")]);
/// ```
///
/// ```compile_fail
/// use effect_std::prelude::*;
///
/// #[effect_fn("load_cart", no_span)]
/// fn load_cart() -> Effect<u8> {
///     Ok(1)
/// }
/// ```
#[proc_macro_attribute]
pub fn effect_fn(args: TokenStream, item: TokenStream) -> TokenStream {
    effect_fn::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a trait, struct, or enum a service, with helpers to use and provide it.
///
/// `#[service]` identifies the service by its path, computed at compile time as
/// `concat!(module_path!(), "::", "CartStore")`: `CartStore` in module `cart` of crate `shop` is
/// the service `"shop::cart::CartStore"`, and the identifier follows the item when it is renamed
/// or moved. `#[service("shop/CartStore")]` sets the identifier instead, for one that must stay
/// stable across crates and runtimes, such as a service a TypeScript or Swift program shares.
///
/// On a struct or enum `CartStore`, the attribute implements `Service` for `CartStore` and adds:
///
/// - `CartStore::get()`: the service from the environment, an `Arc<CartStore>`;
/// - `CartStore::use_effect(f)`: the effect `f` builds from the service;
/// - `CartStore::use_sync(f)`: the value `f` computes from the service;
/// - `CartStore::layer(value)` or `value.into_layer()`, `CartStore::layer_arc(arc)`,
///   `CartStore::layer_effect(effect)`, and `CartStore::layer_scoped(scoped)`:
///   `Layer::succeed`, `Layer::succeed_arc`, `Layer::effect`, and `Layer::scoped` for this
///   service.
///
/// On a trait `CartStore`, the service is the trait object `dyn CartStore`: effects require it as
/// `Has<dyn CartStore>`, read it with `yield_!(dyn CartStore)` as an `Arc<dyn CartStore>`, and
/// any implementation can provide it. The trait must be dyn compatible and have `Send + Sync`
/// among its supertraits. The attribute implements `Service` for `dyn CartStore` and adds:
///
/// - `<dyn CartStore>::get()`, `<dyn CartStore>::use_effect(f)`, `<dyn CartStore>::use_sync(f)`,
///   and `<dyn CartStore>::layer_arc(arc)`, as for a struct;
/// - to every implementation `SqliteCartStore`, through default methods of the trait that
///   require `Self: Sized` and so keep the trait dyn compatible: `store.into_layer()` or
///   `CartStore::layer(store)`, `SqliteCartStore::layer_effect(effect)`, and
///   `SqliteCartStore::layer_scoped(scoped)`, layers providing the implementation as
///   `dyn CartStore`.
///
/// Like the effects of the library, the helpers are generic over their failure type and
/// environment (`E` and `R`, or `E` and `In` for layers), so they fit any body. The helpers of a
/// struct or enum, and those of `dyn CartStore`, have the item's visibility. The item cannot be
/// generic: a service is one type under one identifier.
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service("example/Counter")]
/// struct Counter {
///     start: u32,
/// }
///
/// fn next<R: Has<Counter>>() -> Effect<u32, std::convert::Infallible, R> {
///     Counter::use_sync(|counter: &Counter| counter.start + 1)
/// }
///
/// assert_eq!(<Counter as Service>::ID, "example/Counter");
/// let program = next().provide(Counter { start: 41 }.into_layer());
/// assert_eq!(program.run_sync().ok(), Some(42));
/// ```
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service]
/// trait Greeter: Send + Sync {
///     fn greet(&self, name: &str) -> String;
/// }
///
/// struct English;
///
/// impl Greeter for English {
///     fn greet(&self, name: &str) -> String {
///         format!("Hello, {name}")
///     }
/// }
///
/// #[effect_fn(requires(dyn Greeter))]
/// fn welcome(name: &'static str) -> Effect<String, std::convert::Infallible, R> {
///     let greeter: Arc<dyn Greeter> = yield_!(dyn Greeter);
///     Ok(greeter.greet(name))
/// }
///
/// assert_eq!(<dyn Greeter as Service>::ID, concat!(module_path!(), "::Greeter"));
/// let program = welcome("Ada").provide(English.into_layer());
/// assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada"));
/// ```
#[proc_macro_attribute]
pub fn service(args: TokenStream, item: TokenStream) -> TokenStream {
    service::expand(args.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Turns a struct listing services into a named environment, with the layer that provides them
/// all.
///
/// On `pub struct AppLayer(dyn CartStore, Pricing);`, or the named form
/// `pub struct AppLayer { store: dyn CartStore, pricing: Pricing }`, the attribute replaces each
/// field with a private proof that the service is present; implements `Has<dyn CartStore>`,
/// `Has<Pricing>`, `Debug`, `Clone`, `Copy`, `PartialEq`, `Eq`, and `Hash` for `AppLayer`; and
/// adds a constructor with the struct's visibility:
///
/// ```text
/// fn layer<E, RIn>(
///     cart_store: Layer<Single<dyn CartStore>, E, RIn>,
///     pricing: Layer<Single<Pricing>, E, RIn>,
/// ) -> Layer<AppLayer, E, RIn>
/// ```
///
/// It merges one layer per service, in field order, naming each parameter after its field or,
/// in the tuple form, after its service type or trait in snake case. Omitting a layer or passing
/// the layer of another service is a compile error, and since only layers carry the proofs, the
/// layer is the only way to build an `AppLayer`. Listing a service twice is rejected.
///
/// ```
/// use effect_std::prelude::*;
///
/// #[service]
/// trait Greeter: Send + Sync {
///     fn greeting(&self) -> &'static str;
/// }
///
/// struct English;
///
/// impl Greeter for English {
///     fn greeting(&self) -> &'static str {
///         "Hello"
///     }
/// }
///
/// #[service]
/// struct Audience(&'static str);
///
/// #[layer]
/// struct AppLayer(dyn Greeter, Audience);
///
/// fn greet<R: Has<dyn Greeter> + Has<Audience>>() -> Effect<String, std::convert::Infallible, R> {
///     effect! {
///         let (greeter, audience) = (yield_!(dyn Greeter), yield_!(Audience));
///         Ok(format!("{}, {}", greeter.greeting(), audience.0))
///     }
/// }
///
/// let layer: Layer<AppLayer> = AppLayer::layer(English.into_layer(), Audience("Ada").into_layer());
/// let runtime = ManagedRuntime::new(layer);
/// assert_eq!(runtime.run_sync(greet()).ok().as_deref(), Some("Hello, Ada"));
/// ```
#[proc_macro_attribute]
pub fn layer(args: TokenStream, item: TokenStream) -> TokenStream {
    layer::expand(args.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Turns a function returning an effect into a test that runs it on the deterministic test
/// runtime of `effect_testing`.
///
/// The function takes no parameters and returns the effect, usually an `effect!` body; the test
/// passes when the effect succeeds and fails with the effect's failure report otherwise. Other
/// attributes, such as `#[should_panic]` or `#[ignore]`, apply to the generated test. Import the
/// attribute from `effect_testing` or `core_effect::testing`; the generated code names whichever
/// the crate depends on.
///
/// ```
/// use std::convert::Infallible;
/// use std::time::Duration;
///
/// use effect_std::prelude::*;
/// use effect_testing::{TestClock, effect_test};
///
/// #[effect_test]
/// fn a_long_nap_passes_in_no_time() -> Effect<(), Infallible> {
///     effect! {
///         let nap = Effect::<(), Infallible>::sleep(Duration::from_secs(3600)).as_value("rested");
///         let fiber = yield_!(nap.fork_child());
///         yield_!(TestClock::advance(Duration::from_secs(3600)));
///         assert_eq!(yield_!(fiber.join()), "rested");
///         Ok(())
///     }
/// }
/// # fn main() {}
/// ```
#[proc_macro_attribute]
pub fn effect_test(args: TokenStream, item: TokenStream) -> TokenStream {
    effect_test::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Expands `effect!`, `scoped!`, and `scoped_effect!`: `$crate; kind; body`.
#[doc(hidden)]
#[proc_macro]
pub fn __effect_body(input: TokenStream) -> TokenStream {
    body::expand_macro(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Expands `merge_layers!`: `$crate; layers`.
#[doc(hidden)]
#[proc_macro]
pub fn __merge_layers(input: TokenStream) -> TokenStream {
    provide::merge_layers(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Expands `provide_service!`: `$crate; arguments`.
#[doc(hidden)]
#[proc_macro]
pub fn __provide_service(input: TokenStream) -> TokenStream {
    provide::provide_service(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Expands `provide!`: `$crate; arguments`.
#[doc(hidden)]
#[proc_macro]
pub fn __provide(input: TokenStream) -> TokenStream {
    provide::provide(input.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}
