use crate::{Effect, Effectful, ScopedEffect};

mod sealed {
    pub trait Sealed {}
}

/// Whether a computation needs an enclosing resource scope.
pub trait ScopeKind: sealed::Sealed + Sized + 'static {
    /// The concrete computation with this scope requirement.
    type Output<A: Send + 'static, E: Send + Sync + 'static, R: 'static>: Effectful<Success = A, Failure = E, Requirements = R, Scope = Self>
        + Clone
        + Send
        + Sync;

    #[doc(hidden)]
    fn into_raw<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        output: Self::Output<A, E, R>,
    ) -> effect_rt::Effect;

    #[doc(hidden)]
    fn from_raw_unchecked<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        raw: effect_rt::Effect,
    ) -> Self::Output<A, E, R>;
}

/// A computation that does not need an enclosing resource scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unscoped {}

/// A computation whose resources belong to an enclosing scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scoped {}

impl sealed::Sealed for Unscoped {}
impl sealed::Sealed for Scoped {}

impl ScopeKind for Unscoped {
    type Output<A: Send + 'static, E: Send + Sync + 'static, R: 'static> = Effect<A, E, R>;

    fn into_raw<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        output: Effect<A, E, R>,
    ) -> effect_rt::Effect {
        output.into_raw()
    }
    fn from_raw_unchecked<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        raw: effect_rt::Effect,
    ) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(raw)
    }
}

impl ScopeKind for Scoped {
    type Output<A: Send + 'static, E: Send + Sync + 'static, R: 'static> = ScopedEffect<A, E, R>;

    fn into_raw<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        output: ScopedEffect<A, E, R>,
    ) -> effect_rt::Effect {
        output.into_raw()
    }
    fn from_raw_unchecked<A: Send + 'static, E: Send + Sync + 'static, R: 'static>(
        raw: effect_rt::Effect,
    ) -> ScopedEffect<A, E, R> {
        ScopedEffect::from_raw_unchecked(raw)
    }
}

/// Combines requirements: either scoped input makes the result scoped.
pub trait CombineScope<Other: ScopeKind>: ScopeKind {
    /// The scope requirement retained by the composition.
    type Combined: ScopeKind;
}

impl CombineScope<Unscoped> for Unscoped {
    type Combined = Unscoped;
}
impl CombineScope<Scoped> for Unscoped {
    type Combined = Scoped;
}
impl CombineScope<Unscoped> for Scoped {
    type Combined = Scoped;
}
impl CombineScope<Scoped> for Scoped {
    type Combined = Scoped;
}
