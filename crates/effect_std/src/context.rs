use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::Context as RawContext;

use crate::requirements::{Has, NoRequirements, Service, Single};

/// A context value with a default: configuration the runtime and effects read, such as the
/// clock or the log level, that a context may override.
///
/// ```
/// use effect_std::Reference;
///
/// struct RetryBudget;
/// impl Reference for RetryBudget {
///     type Value = u32;
///     const ID: &'static str = "app/RetryBudget";
///     fn default_value() -> u32 {
///         3
///     }
/// }
/// ```
pub trait Reference: Send + Sync + 'static {
    /// The value the reference holds.
    type Value: Clone + Send + Sync + 'static;

    /// The identifier the value is stored under, such as `"effect/Clock"`.
    const ID: &'static str;

    /// The value when the context does not set one.
    fn default_value() -> Self::Value;
}

/// The services and references an environment `R` provides.
///
/// Services are looked up by their [`Service::ID`]; `R`'s [`Has`] bounds prove at compile time
/// which services are present. A context holds each service as an `Arc<S>`, so it holds unsized
/// services such as `dyn CartStore` exactly as it holds sized ones.
///
/// ```
/// use std::sync::Arc;
/// use effect_std::{Context, Service, Single};
///
/// trait Greeter: Send + Sync {
///     fn greet(&self) -> String;
/// }
/// impl Service for dyn Greeter {
///     const ID: &'static str = "example/Greeter";
/// }
///
/// struct English;
/// impl Greeter for English {
///     fn greet(&self) -> String {
///         String::from("Hello")
///     }
/// }
///
/// let context: Context<Single<dyn Greeter>> = Context::from_arc(Arc::new(English));
/// assert_eq!(context.get::<dyn Greeter>().greet(), "Hello");
/// ```
pub struct Context<R = NoRequirements> {
    raw: RawContext,
    _marker: PhantomData<fn() -> R>,
}

impl Context<NoRequirements> {
    /// A context with no services.
    #[must_use]
    pub fn empty() -> Self {
        Self::from_raw_unchecked(RawContext::empty())
    }
}

impl Default for Context<NoRequirements> {
    /// A context with no services, like [`Context::empty`].
    fn default() -> Self {
        Self::empty()
    }
}

impl<S: Service> Context<Single<S>> {
    /// A context holding `service`.
    #[must_use]
    pub fn new(service: S) -> Self {
        Self::from_arc(Arc::new(service))
    }
}

impl<S: Service + ?Sized> Context<Single<S>> {
    /// A context holding the shared `service`, which may be unsized, such as an
    /// `Arc<dyn CartStore>`.
    #[must_use]
    pub fn from_arc(service: Arc<S>) -> Self {
        Self::from_raw_unchecked(RawContext::empty().insert(S::ID, service_entry(service)))
    }
}

impl<R> Context<R> {
    pub(crate) fn from_raw_unchecked(raw: RawContext) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The service `S`, which `R` proves is present.
    ///
    /// # Panics
    ///
    /// Panics if the context lacks `S` although `R: Has<S>`, which only a context assembled
    /// around this crate's checks can cause.
    #[must_use]
    pub fn get<S: Service + ?Sized>(&self) -> &S
    where
        R: Has<S>,
    {
        match self.try_get::<S>() {
            Some(service) => service,
            None => panic!("the context lacks the service `{}` its environment requires", S::ID),
        }
    }

    /// The service `S`, if present.
    #[must_use]
    pub fn try_get<S: Service + ?Sized>(&self) -> Option<&S> {
        self.raw.get(S::ID).and_then(stored_service::<S>).map(|service| &**service)
    }

    /// The value of the reference `Ref`, or its default when the context does not set it.
    #[must_use]
    pub fn reference<Ref: Reference>(&self) -> Ref::Value {
        reference_value::<Ref>(&self.raw)
    }

    /// The context with `value` set for the reference `Ref`.
    #[must_use]
    pub fn with_reference<Ref: Reference>(&self, value: Ref::Value) -> Self {
        Self::from_raw_unchecked(self.raw.insert(Ref::ID, Arc::new(value)))
    }

    /// The erased context, for interop with `effect_rt`.
    #[must_use]
    pub fn into_raw(self) -> RawContext {
        self.raw
    }

    /// Borrows the erased context.
    #[must_use]
    pub fn as_raw(&self) -> &RawContext {
        &self.raw
    }
}

/// The erased entry a context stores for the service `S`: its `Arc<S>`, erased once more, so
/// sized and unsized services share one representation.
pub(crate) fn service_entry<S: Service + ?Sized>(service: Arc<S>) -> Arc<dyn Any + Send + Sync> {
    Arc::new(service)
}

/// The service `S` in an erased context entry; `None` when the entry is not an `S`.
pub(crate) fn stored_service<S: Service + ?Sized>(
    entry: &Arc<dyn Any + Send + Sync>,
) -> Option<&Arc<S>> {
    entry.downcast_ref::<Arc<S>>()
}

pub(crate) fn reference_value<Ref: Reference>(raw: &RawContext) -> Ref::Value {
    raw.get_as::<Ref::Value>(Ref::ID)
        .map_or_else(Ref::default_value, |value| Ref::Value::clone(&value))
}

impl<R> Clone for Context<R> {
    fn clone(&self) -> Self {
        Self::from_raw_unchecked(self.raw.clone())
    }
}

impl<R> fmt::Debug for Context<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Context").field(&self.raw).finish()
    }
}
