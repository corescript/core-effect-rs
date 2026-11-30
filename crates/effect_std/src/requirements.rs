use std::fmt;
use std::marker::PhantomData;

/// The environment of an effect that requires no services.
///
/// `Effect::run` accepts only effects whose requirements are `NoRequirements`; effects written
/// generically over `R` instantiate it here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct NoRequirements(());

/// A service: a value effects require from their environment, identified by a stable string.
///
/// The `#[service("namespace/Name")]` attribute implements it; by hand:
///
/// ```
/// use effect_std::Service;
///
/// struct CartStore;
/// impl Service for CartStore {
///     const ID: &'static str = "shop/CartStore";
/// }
/// ```
pub trait Service: Send + Sync + 'static {
    /// The identifier the service is stored under in a context, such as `"shop/CartStore"`.
    const ID: &'static str;
}

/// A proof that an environment provides the service `S`.
///
/// Only this crate constructs witnesses, and only when it binds a real `S` into a context
/// (`provide_service`, layers, and the environment macros), so an environment that implements
/// [`Has<S>`] can only be built from something that provides `S`.
pub struct ServiceWitness<S: Service> {
    _private: (),
    _marker: PhantomData<fn() -> S>,
}

impl<S: Service> ServiceWitness<S> {
    pub(crate) const fn new() -> Self {
        Self { _private: (), _marker: PhantomData }
    }
}

impl<S: Service> Clone for ServiceWitness<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Service> Copy for ServiceWitness<S> {}

impl<S: Service> fmt::Debug for ServiceWitness<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServiceWitness<{}>", S::ID)
    }
}

/// The capability of an environment `Self` to provide the service `S`.
///
/// Effects state their requirements as bounds: an effect generic over
/// `R: Has<CartStore> + Has<Logger>` needs both services, in any order, and runs in any
/// environment that provides at least those.
pub trait Has<S: Service>: 'static {
    /// The proof that this environment provides `S`.
    fn witness(&self) -> ServiceWitness<S>;
}

/// The environment holding exactly one service, `S`.
pub struct Single<S: Service>(ServiceWitness<S>);

impl<S: Service> Has<S> for Single<S> {
    fn witness(&self) -> ServiceWitness<S> {
        self.0
    }
}

impl<S: Service> From<ServiceWitness<S>> for Single<S> {
    fn from(witness: ServiceWitness<S>) -> Self {
        Self(witness)
    }
}

impl<S: Service> fmt::Debug for Single<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Single<{}>", S::ID)
    }
}
