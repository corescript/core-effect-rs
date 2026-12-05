use std::any::Any;
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;

pub use effect_rt::ExecutionStrategy;
use effect_rt::{
    Context as RawContext, Effect as RawEffect, Exit as RawExit, Scope as RawScope,
    Value as RawValue,
};

use crate::context::{service_entry, stored_service};
use crate::convert::{exit_from_raw, exit_to_raw, succeed_once, typed};
use crate::effect::Effect;
use crate::exit::Exit;
use crate::requirements::Service;

/// Where finalizers are registered: they run, uninterruptibly and in reverse order, when the
/// scope closes, and see how it closed as an [`Exit<(), ()>`](Exit) without values.
///
/// A [`ScopedEffect`](crate::ScopedEffect) runs with the scope [`Effect::scoped`] opens for it;
/// the scope is also a [`Service`] for code that needs it explicitly.
#[derive(Clone)]
pub struct Scope {
    raw: RawScope,
}

impl Service for Scope {
    const ID: &'static str = "effect/Scope";
}

impl Scope {
    pub(crate) fn from_raw(raw: RawScope) -> Self {
        Self { raw }
    }

    /// The erased scope, for interop with `effect_rt`.
    #[must_use]
    pub fn as_raw(&self) -> &RawScope {
        &self.raw
    }

    /// Registers `finalizer` to run when the scope closes; on a closed scope it runs at once.
    pub fn add_finalizer<X, E, R>(&self, finalizer: Effect<X, Infallible>) -> Effect<(), E, R> {
        let finalizer = finalizer.into_raw();
        self.add_finalizer_raw(move |_| finalizer.clone())
    }

    /// Registers the finalizer `f` builds from how the scope closed; on a closed scope it runs at
    /// once with the exit the scope closed with.
    pub fn add_finalizer_exit<X, E, R>(
        &self,
        f: impl Fn(&Exit<(), ()>) -> Effect<X, Infallible> + Send + Sync + 'static,
    ) -> Effect<(), E, R> {
        self.add_finalizer_raw(move |exit| f(&erased_exit(exit)).into_raw())
    }

    pub(crate) fn add_finalizer_raw<E, R>(
        &self,
        finalizer: impl Fn(&RawExit) -> RawEffect + Send + Sync + 'static,
    ) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.raw.add_finalizer(finalizer).map(|_| RawValue::unit()))
    }

    /// Opens a child scope that closes when this one does, with `strategy` or this scope's.
    pub fn fork<E, R>(&self, strategy: Option<ExecutionStrategy>) -> Effect<CloseableScope, E, R> {
        Effect::from_raw_unchecked(self.raw.fork(strategy).flat_map(typed(|raw: RawScope| {
            succeed_once(CloseableScope { scope: Scope::from_raw(raw) })
        })))
    }

    /// The scope as a context entry, stored like every other service so that both the scoped
    /// runtime and service lookups find it.
    pub(crate) fn into_context_entry(self) -> Arc<dyn Any + Send + Sync> {
        service_entry(Arc::new(self))
    }

    /// The scope `context` holds, if any.
    pub(crate) fn from_context(context: &RawContext) -> Option<Self> {
        context.get(Self::ID).and_then(stored_service::<Self>).map(|scope| Self::clone(scope))
    }
}

pub(crate) fn erased_exit(exit: &RawExit) -> Exit<(), ()> {
    exit_from_raw(exit.erased())
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Scope").field(&self.raw).finish()
    }
}

/// A [`Scope`] its owner closes explicitly.
///
/// ```
/// use std::convert::Infallible;
/// use effect_std::{CloseableScope, Effect, ExecutionStrategy, Exit, Scope};
///
/// let closeable = CloseableScope::new(ExecutionStrategy::Sequential);
/// let scope: &Scope = closeable.scope();
/// let registered: Effect<(), Infallible> = scope.add_finalizer(Effect::<(), Infallible>::unit());
/// assert!(registered.run_sync().is_ok());
/// assert!(closeable.close::<Infallible, _>(Exit::succeed(())).run_sync().is_ok());
/// ```
#[derive(Clone)]
pub struct CloseableScope {
    scope: Scope,
}

impl CloseableScope {
    /// An effect that opens a scope whose finalizers run with `strategy`.
    pub fn make<E, R>(strategy: ExecutionStrategy) -> Effect<Self, E, R> {
        Effect::from_raw_unchecked(RawEffect::suspend(move || succeed_once(Self::new(strategy))))
    }

    /// An open scope whose finalizers run with `strategy`, created synchronously outside any
    /// effect.
    #[must_use]
    pub fn new(strategy: ExecutionStrategy) -> Self {
        Self { scope: Scope::from_raw(RawScope::new(strategy)) }
    }

    /// Closes the scope with `exit`, running its finalizers; closing again does nothing. Fails
    /// with the defects of any finalizer that failed, after all have run.
    pub fn close<E, R>(&self, exit: Exit<(), ()>) -> Effect<(), E, R> {
        Effect::from_raw_unchecked(self.scope.raw.close(exit_to_raw(exit)))
    }

    pub(crate) fn close_raw(&self, exit: &RawExit) -> RawEffect {
        self.scope.raw.close(exit.erased())
    }

    /// The scope, for registering finalizers.
    #[must_use]
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
}

impl AsRef<Scope> for CloseableScope {
    fn as_ref(&self) -> &Scope {
        &self.scope
    }
}

/// The scope, without the ability to close it.
impl From<CloseableScope> for Scope {
    fn from(closeable: CloseableScope) -> Self {
        closeable.scope
    }
}

impl fmt::Debug for CloseableScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CloseableScope").field(&self.scope.raw).finish()
    }
}
