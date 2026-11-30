use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use effect_rt::RawContext;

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
/// which services are present.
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

impl<S: Service> Context<Single<S>> {
    /// A context holding `service`.
    #[must_use]
    pub fn make(service: S) -> Self {
        Self::from_raw_unchecked(RawContext::empty().insert(S::ID, Arc::new(service)))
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
    pub fn get<S: Service>(&self) -> &S
    where
        R: Has<S>,
    {
        match self.get_option::<S>() {
            Some(service) => service,
            None => panic!("the context lacks the service `{}` its environment requires", S::ID),
        }
    }

    /// The service `S`, if present.
    #[must_use]
    pub fn get_option<S: Service>(&self) -> Option<&S> {
        self.raw.get(S::ID).and_then(|entry| entry.downcast_ref::<S>())
    }

    /// The value of the reference `Ref`, or its default when the context does not set it.
    #[must_use]
    pub fn get_reference<Ref: Reference>(&self) -> Ref::Value {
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
