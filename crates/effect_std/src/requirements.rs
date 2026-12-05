use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;

/// The environment of an effect that requires no services.
///
/// `Effect::run` accepts only effects whose requirements are `NoRequirements`; effects written
/// generically over `R` instantiate it here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NoRequirements(());

/// A service: a value effects require from their environment, identified by a stable string.
///
/// A service may be unsized: the [`#[service]`](crate::service) attribute on a trait
/// `CartStore` makes the trait object `dyn CartStore` the service, provided and read as an
/// `Arc<dyn CartStore>`. Contexts store every service as an `Arc`, so sized and unsized services
/// behave alike.
///
/// The `#[service]` attribute implements it; by hand:
///
/// ```
/// use effect_std::Service;
///
/// struct CartStore;
/// impl Service for CartStore {
///     const ID: &'static str = "shop/CartStore";
/// }
///
/// trait Clock: Send + Sync {}
/// impl Service for dyn Clock {
///     const ID: &'static str = "shop/Clock";
/// }
/// ```
pub trait Service: Send + Sync + 'static {
    /// The identifier the service is stored under in a context, such as `"shop/CartStore"`.
    const ID: &'static str;
}

/// A proof that an environment provides the service `S`.
///
/// Only this crate constructs witnesses, and only when it binds a real `S` into a context
/// (`provide_service`, layers, and the layer macros), so an environment that implements
/// [`Has<S>`] can only be built from something that provides `S`. Witnesses of one service are
/// interchangeable: any two are equal.
pub struct ServiceWitness<S: Service + ?Sized> {
    _private: (),
    _marker: PhantomData<fn() -> S>,
}

impl<S: Service + ?Sized> ServiceWitness<S> {
    pub(crate) const fn new() -> Self {
        Self { _private: (), _marker: PhantomData }
    }
}

impl<S: Service + ?Sized> Clone for ServiceWitness<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Service + ?Sized> Copy for ServiceWitness<S> {}

impl<S: Service + ?Sized> PartialEq for ServiceWitness<S> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<S: Service + ?Sized> Eq for ServiceWitness<S> {}

impl<S: Service + ?Sized> Hash for ServiceWitness<S> {
    fn hash<H: Hasher>(&self, _state: &mut H) {}
}

impl<S: Service + ?Sized> fmt::Debug for ServiceWitness<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServiceWitness<{}>", S::ID)
    }
}

/// The capability of an environment `Self` to provide the service `S`.
///
/// Effects state their requirements as bounds: an effect generic over
/// `R: Has<CartStore> + Has<dyn Logger>` needs both services, in any order, and runs in any
/// environment that provides at least those.
pub trait Has<S: Service + ?Sized>: 'static {
    /// The proof that this environment provides `S`.
    #[must_use]
    fn witness(&self) -> ServiceWitness<S>;
}

/// The environment holding exactly one service, `S`.
pub struct Single<S: Service + ?Sized>(ServiceWitness<S>);

impl<S: Service + ?Sized> Has<S> for Single<S> {
    fn witness(&self) -> ServiceWitness<S> {
        self.0
    }
}

impl<S: Service + ?Sized> Clone for Single<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Service + ?Sized> Copy for Single<S> {}

impl<S: Service + ?Sized> PartialEq for Single<S> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<S: Service + ?Sized> Eq for Single<S> {}

impl<S: Service + ?Sized> Hash for Single<S> {
    fn hash<H: Hasher>(&self, _state: &mut H) {}
}

impl<S: Service + ?Sized> fmt::Debug for Single<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Single<{}>", S::ID)
    }
}
