//! Procedural macros for `effect_std`: effect authoring, services, environments, and layer
//! composition.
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
mod environment;
mod krate;
mod provide;
mod service;
mod yields;

use proc_macro::TokenStream;

/// Turns a function's body into the body of the `Effect` or `ScopedEffect` it returns.
///
/// The body is that of `effect!`, or of `scoped_effect!` when the function returns a
/// `ScopedEffect`: ordinary Rust ending in a `Result`, where `yield_!(effect)` runs an effect and
/// `yield_!(Service)` reads a service. Calling the function only builds the effect.
///
/// - `#[effect_fn("span_name")]` runs the effect inside that span.
/// - `#[effect_fn("span_name", requires(A, B))]`, with or without the span, bounds the effect's
///   environment — the third type argument of the return type, `R` in `Effect<Cart, Error, R>`
///   — by `Has<A> + Has<B>`, declaring it as a type parameter when the function does not.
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
/// #[service("shop/CartStore")]
/// struct CartStore {
///     carts: Vec<&'static str>,
/// }
///
/// #[derive(Debug, PartialEq)]
/// enum LoadCartError {
///     NotFound(String),
/// }
///
/// #[effect_fn("loadCart", requires(CartStore))]
/// fn load_cart(id: String) -> Effect<&'static str, LoadCartError, R> {
///     let store: Arc<CartStore> = yield_!(CartStore);
///     store.carts.iter().copied().find(|cart| *cart == id).ok_or(LoadCartError::NotFound(id))
/// }
///
/// let store = || CartStore { carts: vec!["42"] };
/// assert_eq!(load_cart("42".into()).provide_service(store()).run_sync().ok(), Some("42"));
/// assert!(matches!(
///     load_cart("7".into()).provide_service(store()).run_sync(),
///     Err(RunError::Fail(LoadCartError::NotFound(id))) if id == "7"
/// ));
/// ```
#[proc_macro_attribute]
pub fn effect_fn(args: TokenStream, item: TokenStream) -> TokenStream {
    effect_fn::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes a struct or enum a service under the identifier given, with helpers to use and provide
/// it.
///
/// `#[service("shop/CartStore")]` on `CartStore` implements `Service` with that `ID` and adds:
///
/// - `CartStore::get()`: the service from the environment, an `Arc<CartStore>`;
/// - `CartStore::use_effect(f)`: the effect `f` builds from the service;
/// - `CartStore::use_sync(f)`: the value `f` computes from the service;
/// - `CartStore::layer(value)`, `CartStore::layer_effect(effect)`, and
///   `CartStore::layer_scoped(scoped)`: `Layer::succeed`, `Layer::effect`, and `Layer::scoped`
///   for this service.
///
/// Like the effects of the library, the helpers are generic over their failure type and
/// environment (`E` and `R`, or `E` and `In` for layers), so they fit any body. The helpers
/// have the type's visibility. The type cannot be generic: a service is one type under one
/// identifier.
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
/// let program = next().provide(Counter::layer(Counter { start: 41 }));
/// assert_eq!(program.run_sync().ok(), Some(42));
/// ```
#[proc_macro_attribute]
pub fn service(args: TokenStream, item: TokenStream) -> TokenStream {
    service::expand(args.into(), item.into()).unwrap_or_else(syn::Error::into_compile_error).into()
}

/// Turns a struct listing services into an environment that provides them all.
///
/// On `pub struct AppEnv(CartStore, Logger);`, or the named form
/// `pub struct AppEnv { store: CartStore, logger: Logger }`, the attribute replaces each field with
/// a private proof that the service is present, implements `Has<CartStore>`, `Has<Logger>`, and
/// `Debug` for `AppEnv`, and adds a constructor with the struct's visibility:
///
/// ```text
/// fn layer<E, RIn>(
///     cart_store: Layer<Single<CartStore>, E, RIn>,
///     logger: Layer<Single<Logger>, E, RIn>,
/// ) -> Layer<AppEnv, E, RIn>
/// ```
///
/// It merges one layer per service, in field order, naming each parameter after its field or,
/// in the tuple form, after its service type in snake case. Omitting a layer or passing the
/// layer of another service is a compile error, and since only layers carry the proofs, the
/// layer is the only way to build an `AppEnv`. Listing a service twice is rejected.
///
/// ```
/// use effect_std::prelude::*;
///
/// #[service("example/Greeter")]
/// struct Greeter(&'static str);
///
/// #[service("example/Audience")]
/// struct Audience(&'static str);
///
/// #[environment]
/// struct AppEnv(Greeter, Audience);
///
/// fn greet<R: Has<Greeter> + Has<Audience>>() -> Effect<String, std::convert::Infallible, R> {
///     effect! {
///         let (greeter, audience) = (yield_!(Greeter), yield_!(Audience));
///         Ok(format!("{}, {}", greeter.0, audience.0))
///     }
/// }
///
/// let layer: Layer<AppEnv> =
///     AppEnv::layer(Greeter::layer(Greeter("Hello")), Audience::layer(Audience("Ada")));
/// let runtime = ManagedRuntime::make(layer);
/// assert_eq!(runtime.run_sync(greet()).ok().as_deref(), Some("Hello, Ada"));
/// ```
#[proc_macro_attribute]
pub fn environment(args: TokenStream, item: TokenStream) -> TokenStream {
    environment::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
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
///         yield_!(TestClock::adjust(Duration::from_secs(3600)));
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
