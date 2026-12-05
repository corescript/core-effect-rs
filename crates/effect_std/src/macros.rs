//! The function-like authoring and requirement macros. Each forwards to `effect_macros` with
//! `$crate`, so the code it generates names this crate however the caller reaches it.

/// Builds an [`Effect`](crate::Effect) from sequential Rust code.
///
/// The body is ordinary Rust that ends with a `Result<A, E>`: `?`, `return`, `match`, loops, and
/// borrows work unchanged. Inside it, [`yield_!`](crate::yield_) runs an effect and evaluates to
/// its value, and `yield_!(Service)` or `yield_!(dyn Service)` evaluates to that service from the
/// environment. Every yielded effect shares the body's failure type and environment. A leading
/// `"span_name",` runs the effect inside that span, as
/// [`Effectful::with_span`](crate::Effectful::with_span) does.
///
/// The macro writes the closure of [`Effect::generator`](crate::Effect::generator) for you.
///
/// # Captures
///
/// An effect can run any number of times — retrying and repeating run it again — so the body is
/// a closure the runtime calls once per run. Each local variable the body uses without binding it
/// is therefore cloned twice: once when the macro builds the effect, so the variable stays usable
/// afterwards, and again at the start of every run, so each run starts from the same value.
/// Captured variables must be `Clone + Send + Sync + 'static`; each run's copy is mutable.
///
/// The macro finds captures from the body's syntax. It captures a lowercase name the body uses
/// as a value, including a name inside the format string of a macro (`format!("{id}")`) and the
/// names nested `effect!`, `scoped!`, and `scoped_effect!` bodies capture. It does not capture:
///
/// - a name used only as a callee, `helper(x)`, which it takes to be a function: call a captured
///   closure as `(callback)(x)`;
/// - paths (`config::DEFAULT`, `Self::new`), names starting with an uppercase letter (types,
///   constants, and variants), and macro names;
/// - `self`, which is a compile error: bind what the body needs first
///   (`let store = self.store.clone();`).
///
/// ```
/// use effect_std::prelude::*;
///
/// let base = 40;
/// let answer: Effect<u32, String> = effect! { "answer",
///     let bonus = yield_!(Effect::succeed(2));
///     if bonus > 10 {
///         return Err(format!("a bonus of {bonus} is too large"));
///     }
///     Ok(base + bonus)
/// };
/// assert_eq!(answer.clone().run_sync().ok(), Some(42));
/// assert_eq!(answer.run_sync().ok(), Some(42));
/// assert_eq!(base, 40);
/// ```
#[macro_export]
macro_rules! effect {
    ($($body:tt)*) => {
        $crate::__private::effect_body! { $crate; effect; $($body)* }
    };
}

/// Builds an [`Effect`](crate::Effect) from a body that acquires resources: the body runs in a
/// new scope, which closes when the body ends, however it ends, releasing what the body acquired
/// in reverse order.
///
/// The body is that of [`effect!`](crate::effect), captures included; its `yield_!` also takes a
/// [`ScopedEffect`](crate::ScopedEffect), or any [`Effectful`](crate::Effectful) value scoped
/// like one, which acquires into the body's scope. The macro expands
/// to [`Effect::scoped`](crate::Effect::scoped) of a
/// [`ScopedEffect::generator`](crate::ScopedEffect::generator).
///
/// ```
/// use std::sync::{Arc, Mutex, PoisonError};
/// use effect_std::prelude::*;
///
/// type Log = Arc<Mutex<Vec<&'static str>>>;
///
/// fn record(log: &Log, entry: &'static str) -> Effect<()> {
///     let log = Arc::clone(log);
///     Effect::sync(move || log.lock().unwrap_or_else(PoisonError::into_inner).push(entry))
/// }
///
/// let log = Log::default();
/// let program: Effect<&str> = scoped! {
///     let release_log = log.clone();
///     let connection = yield_!(Effect::acquire_release(
///         Effect::succeed("connection"),
///         move |_, _| record(&release_log, "released"),
///     ));
///     yield_!(record(&log, "used"));
///     Ok(connection)
/// };
/// assert_eq!(program.run_sync().ok(), Some("connection"));
/// assert_eq!(*log.lock().unwrap_or_else(PoisonError::into_inner), ["used", "released"]);
/// ```
#[macro_export]
macro_rules! scoped {
    ($($body:tt)*) => {
        $crate::__private::effect_body! { $crate; scoped; $($body)* }
    };
}

/// Builds a [`ScopedEffect`](crate::ScopedEffect) from sequential Rust code: what the body
/// acquires is released when the scope it runs in closes, not when the body ends.
///
/// The body is that of [`scoped!`](crate::scoped), captures included. The macro expands to
/// [`ScopedEffect::generator`](crate::ScopedEffect::generator).
///
/// ```
/// use effect_std::prelude::*;
///
/// fn connection() -> ScopedEffect<String> {
///     scoped_effect! {
///         let id = yield_!(Effect::acquire_release(Effect::succeed(7), |_, _| Effect::unit()));
///         Ok(format!("connection {id}"))
///     }
/// }
///
/// let program = Effect::scoped(connection());
/// assert_eq!(program.run_sync().ok().as_deref(), Some("connection 7"));
/// ```
#[macro_export]
macro_rules! scoped_effect {
    ($($body:tt)*) => {
        $crate::__private::effect_body! { $crate; scoped_effect; $($body)* }
    };
}

/// Runs an effect inside an [`effect!`](crate::effect), [`scoped!`](crate::scoped),
/// [`scoped_effect!`](crate::scoped_effect), or [`#[effect_fn]`](crate::effect_fn) body and
/// evaluates to its value.
///
/// - `yield_!(Service)`, a path whose last segment is an UpperCamelCase name, evaluates to the
///   service from the environment, an `Arc<Service>`; the body's environment must prove
///   `Has<Service>`.
/// - `yield_!(dyn Service)`, the trait object of a trait service, evaluates to the service as an
///   `Arc<dyn Service>`; the body's environment must prove `Has<dyn Service>`.
/// - `yield_!(effect)` runs `effect`, any [`Effectful`](crate::Effectful) value that shares the
///   body's failure type and environment. In a scoped body `effect` may also be a
///   [`ScopedEffect`](crate::ScopedEffect), which acquires into the body's scope; elsewhere a
///   scoped effect is a compile error, since nothing would release what it acquires.
///
/// The enclosing macro rewrites `yield_!` before it expands, so this macro only expands outside
/// such a body, where it is a compile error:
///
/// ```compile_fail
/// let value = effect_std::yield_!(effect_std::Effect::<u8>::succeed(1));
/// ```
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service]
/// struct Greeter {
///     greeting: &'static str,
/// }
///
/// #[service]
/// trait Names: Send + Sync {
///     fn name(&self) -> &'static str;
/// }
///
/// struct Ada;
///
/// impl Names for Ada {
///     fn name(&self) -> &'static str {
///         "Ada"
///     }
/// }
///
/// fn greet<R: Has<Greeter> + Has<dyn Names>>() -> Effect<String, std::convert::Infallible, R> {
///     effect! {
///         let greeter: Arc<Greeter> = yield_!(Greeter);
///         let names: Arc<dyn Names> = yield_!(dyn Names);
///         let punctuation = yield_!(Effect::succeed("!"));
///         Ok(format!("{}, {}{punctuation}", greeter.greeting, names.name()))
///     }
/// }
///
/// let program = greet().provide(merge_layers!(
///     Greeter { greeting: "Hello" }.into_layer(),
///     dyn Names => Ada.into_layer(),
/// ));
/// assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada!"));
/// ```
#[macro_export]
macro_rules! yield_ {
    ($($input:tt)*) => {
        ::core::compile_error!(
            "`yield_!` runs only inside `effect!`, `scoped!`, `scoped_effect!`, and `#[effect_fn]` \
             bodies"
        )
    };
}

/// Merges single-service layers into one layer that provides all their services.
///
/// Each argument is a `Layer<Single<S>, E, In>`, all with the same `E` and `In`. The macro needs
/// each service type: write `Service => layer`, or `dyn Service => layer` for a trait service,
/// or let it read a struct or enum service from a call of an associated function,
/// `CartStore::layer(…)` or `CartStore { … }.into_layer()`, or from the service a
/// `Layer::succeed(…)` call provides. The merged environment is a type local to the expansion,
/// proved by the layers' witnesses like a [`#[layer]`](crate::layer) struct: effects generic over
/// their environment take it on, but it cannot be named, and services must be named by types
/// outside the enclosing function's generic parameters. Listing a service twice is a compile
/// error.
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service("example/Greeter")]
/// struct Greeter(&'static str);
///
/// #[service("example/Audience")]
/// struct Audience(&'static str);
///
/// fn greet<R: Has<Greeter> + Has<Audience>>() -> Effect<String, std::convert::Infallible, R> {
///     Greeter::use_effect(|greeter: Arc<Greeter>| {
///         Audience::use_sync(move |audience: &Audience| format!("{}, {}", greeter.0, audience.0))
///     })
/// }
///
/// let layer = merge_layers!(
///     Greeter::layer(Greeter("Hello")),
///     Audience => Layer::succeed(Audience("Ada")),
/// );
/// assert_eq!(greet().provide(layer).run_sync().ok().as_deref(), Some("Hello, Ada"));
/// ```
#[macro_export]
macro_rules! merge_layers {
    ($($input:tt)*) => {
        $crate::__private::merge_layers! { $crate; $($input)* }
    };
}

/// Provides one service to an effect and leaves the rest of its requirements.
///
/// `provide_service!(Service => value, in: effect, remaining: [B, C])` provides `value` as
/// `Service` to `effect` and evaluates to the same effect, generic over any environment that
/// proves `Has<B> + Has<C>`. Requiring any service besides `Service`, `B`, and `C` is a compile
/// error. `effect` must still be generic over its environment, as a call of a function generic
/// over `R` is; an effect with a concrete environment uses
/// [`Effectful::provide_service`](crate::Effectful::provide_service) instead.
///
/// A trait service is provided shared: in `provide_service!(dyn Service => value, …)`, `value`
/// is an `Arc` of any implementation, `Arc::new(implementation)`, and `remaining:` lists trait
/// services as `dyn B`.
///
/// `Service =>` can be left out when `value` is a struct literal or a call of an associated
/// function of a struct or enum service type, and `remaining:` when nothing remains. Services
/// must be named by types outside the enclosing function's generic parameters.
///
/// ```
/// use std::sync::Arc;
/// use effect_std::prelude::*;
///
/// #[service("example/Greeter")]
/// struct Greeter(&'static str);
///
/// #[service("example/Audience")]
/// struct Audience(&'static str);
///
/// fn greet<R: Has<Greeter> + Has<Audience>>() -> Effect<String, std::convert::Infallible, R> {
///     effect! {
///         let (greeter, audience) = (yield_!(Greeter), yield_!(Audience));
///         Ok(format!("{}, {}", greeter.0, audience.0))
///     }
/// }
///
/// let needs_audience =
///     provide_service!(Greeter => Greeter("Hello"), in: greet(), remaining: [Audience]);
/// let program = needs_audience.provide_service(Audience("Ada"));
/// assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada"));
/// ```
#[macro_export]
macro_rules! provide_service {
    ($($input:tt)*) => {
        $crate::__private::provide_service! { $crate; $($input)* }
    };
}

/// Provides the services a layer builds to an effect and leaves the rest of its requirements.
///
/// `provide!([A, B] => layer, in: effect, remaining: [C])` builds `layer`, which provides `A`
/// and `B`, and provides them to `effect`, evaluating to the same effect generic over any
/// environment that proves `Has<C>`. Requiring any service besides those listed is a compile
/// error, and so is a layer that does not provide each service listed before `=>`. Trait services
/// are listed as `dyn A`. A layer of one service can be written `A => layer`, or just `layer`
/// when it is a call of an associated function of a struct or enum service type,
/// `A::layer(…)`; `remaining:` can be left out when nothing remains.
///
/// The layer must need nothing itself — `Layer<Out, E>`, with `E` the effect's failure type —
/// so wire its own requirements with [`Layer::provide`](crate::Layer::provide) first. It is
/// memoized as with [`Effectful::provide`](crate::Effectful::provide). As with
/// [`provide_service!`](crate::provide_service), `effect` must still be generic over its
/// environment.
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
/// #[service("example/Punctuation")]
/// struct Punctuation(&'static str);
///
/// #[layer]
/// struct Words(Greeter, Audience);
///
/// fn greet<R>() -> Effect<String, std::convert::Infallible, R>
/// where
///     R: Has<Greeter> + Has<Audience> + Has<Punctuation>,
/// {
///     effect! {
///         let (greeter, audience) = (yield_!(Greeter), yield_!(Audience));
///         let punctuation = yield_!(Punctuation);
///         Ok(format!("{}, {}{}", greeter.0, audience.0, punctuation.0))
///     }
/// }
///
/// let words = Words::layer(Greeter::layer(Greeter("Hello")), Audience::layer(Audience("Ada")));
/// let needs_punctuation =
///     provide!([Greeter, Audience] => words, in: greet(), remaining: [Punctuation]);
/// let program = needs_punctuation.provide_service(Punctuation("!"));
/// assert_eq!(program.run_sync().ok().as_deref(), Some("Hello, Ada!"));
/// ```
#[macro_export]
macro_rules! provide {
    ($($input:tt)*) => {
        $crate::__private::provide! { $crate; $($input)* }
    };
}
