use std::fmt;
use std::mem;
use std::sync::{Arc, LazyLock, Mutex};

use crate::cause::RawCause;
use crate::context::RawContext;
use crate::defect::Defect;
use crate::exit::RawExit;
use crate::fiber::CurrentFiber;
use crate::generator::GenSlot;
use crate::sync::{BoxFuture, lock};
use crate::value::RawValue;

pub(crate) type SuccessFn = Arc<dyn Fn(RawValue) -> RawEffect + Send + Sync>;
pub(crate) type FailureFn = Arc<dyn Fn(RawCause) -> RawEffect + Send + Sync>;
pub(crate) type MapFn = Arc<dyn Fn(RawValue) -> RawValue + Send + Sync>;
pub(crate) type ExitFn = Arc<dyn Fn(&RawExit) -> RawEffect + Send + Sync>;
pub(crate) type FiberFn = Arc<dyn Fn(&CurrentFiber<'_>) -> RawEffect + Send + Sync>;
pub(crate) type AsyncFn = Arc<dyn Fn(&CurrentFiber<'_>) -> AsyncStart + Send + Sync>;
pub(crate) type GenFn = Arc<dyn Fn(GenSlot) -> BoxFuture<RawExit> + Send + Sync>;
pub(crate) type ContextFn = Arc<dyn Fn(&RawContext) -> RawContext + Send + Sync>;

/// The primitive instructions the run loop interprets.
pub(crate) enum Op {
    Sync(Arc<dyn Fn() -> RawExit + Send + Sync>),
    Once(Mutex<Option<RawExit>>),
    WithFiber(FiberFn),
    FlatMap(RawEffect, SuccessFn),
    Map(RawEffect, MapFn),
    Fold { effect: RawEffect, on_failure: Option<FailureFn>, on_success: Option<SuccessFn> },
    Async(AsyncFn),
    Gen(GenFn),
    SetInterruptible(RawEffect, bool),
    Locally(RawEffect, ContextFn),
    OnExit(RawEffect, ExitFn),
    Span(RawEffect, Arc<str>),
    YieldNow,
}

impl Op {
    fn child_mut(&mut self) -> Option<&mut RawEffect> {
        match self {
            Self::FlatMap(child, _)
            | Self::Map(child, _)
            | Self::Fold { effect: child, .. }
            | Self::SetInterruptible(child, _)
            | Self::Locally(child, _)
            | Self::OnExit(child, _)
            | Self::Span(child, _) => Some(child),
            Self::Sync(_)
            | Self::Once(_)
            | Self::WithFiber(_)
            | Self::Async(_)
            | Self::Gen(_)
            | Self::YieldNow => None,
        }
    }
}

// Long chains built with `flat_map` or `map` nest one `Arc` per step. Dropping them recursively
// would overflow the stack, so each drop detaches the chain and frees it iteratively.
impl Drop for Op {
    fn drop(&mut self) {
        let Some(child) = self.child_mut() else { return };
        let mut pending = vec![mem::replace(child, RawEffect::placeholder())];
        while let Some(RawEffect(op)) = pending.pop() {
            if let Ok(mut op) = Arc::try_unwrap(op)
                && let Some(child) = op.child_mut()
            {
                pending.push(mem::replace(child, RawEffect::placeholder()));
            }
        }
    }
}

/// How an asynchronous effect starts: the future the fiber awaits, and the effect to run if the
/// fiber is interrupted while waiting.
pub struct AsyncStart {
    pub(crate) future: BoxFuture<RawExit>,
    pub(crate) on_interrupt: Option<RawEffect>,
}

impl AsyncStart {
    /// Waits for `future`; interruption drops it.
    #[must_use]
    pub fn new(future: impl Future<Output = RawExit> + Send + 'static) -> Self {
        Self { future: Box::pin(future), on_interrupt: None }
    }

    /// Runs `canceler`, uninterruptibly, when interruption drops the future.
    #[must_use]
    pub fn on_interrupt(mut self, canceler: RawEffect) -> Self {
        self.on_interrupt = Some(canceler);
        self
    }
}

impl fmt::Debug for AsyncStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncStart").field("has_canceler", &self.on_interrupt.is_some()).finish()
    }
}

/// Restores the interruptibility that enclosed an [`RawEffect::uninterruptible_mask`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restore {
    interruptible: bool,
}

impl Restore {
    /// `effect`, run with the enclosing region's interruptibility.
    #[must_use]
    pub fn apply(self, effect: RawEffect) -> RawEffect {
        RawEffect::new(Op::SetInterruptible(effect, self.interruptible))
    }
}

/// A lazy, immutable, type-erased description of an effectful computation.
///
/// A `RawEffect` does nothing until a fiber runs it, and it can run any number of times. Clones
/// share the description. The typed `effect_std::Effect` wraps one.
///
/// ```
/// use effect_rt::{RawContext, RawEffect, RawExit, RawValue};
///
/// let effect = RawEffect::from_fn(|| RawExit::Success(RawValue::owned(20_u32)))
///     .map(|value| RawValue::owned(value.take::<u32>().unwrap_or_default() + 22));
///
/// let exit = effect_rt::run_sync(effect, RawContext::empty());
/// assert!(matches!(exit, RawExit::Success(value) if value.downcast_ref::<u32>() == Some(&42)));
/// ```
#[derive(Clone)]
pub struct RawEffect(pub(crate) Arc<Op>);

impl RawEffect {
    pub(crate) fn new(op: Op) -> Self {
        Self(Arc::new(op))
    }

    fn placeholder() -> Self {
        static PLACEHOLDER: LazyLock<RawEffect> = LazyLock::new(|| RawEffect::new(Op::YieldNow));
        PLACEHOLDER.clone()
    }

    /// An effect that calls `f` each time it runs and ends with its exit.
    #[must_use]
    pub fn from_fn(f: impl Fn() -> RawExit + Send + Sync + 'static) -> Self {
        Self::new(Op::Sync(Arc::new(f)))
    }

    /// Success with `()`.
    #[must_use]
    pub fn unit() -> Self {
        static UNIT: LazyLock<RawEffect> = LazyLock::new(|| RawEffect::from_fn(RawExit::unit));
        UNIT.clone()
    }

    /// Ends with `exit` the first time it runs; any later run dies, since the exit's values have
    /// moved out.
    #[must_use]
    pub fn once(exit: RawExit) -> Self {
        Self::new(Op::Once(Mutex::new(Some(exit))))
    }

    /// Failure with `cause`, cloned for each run.
    #[must_use]
    pub fn fail_cause(cause: RawCause) -> Self {
        Self::from_fn(move || RawExit::Failure(cause.clone()))
    }

    /// Failure with a defect.
    #[must_use]
    pub fn die(defect: Defect) -> Self {
        Self::fail_cause(RawCause::die(defect))
    }

    /// Interrupts the running fiber, as if the fiber interrupted itself.
    #[must_use]
    pub fn interrupt() -> Self {
        Self::with_fiber(|fiber| Self::fail_cause(RawCause::interrupt(Some(fiber.id()))))
    }

    /// The effect `f` returns, built anew each time it runs.
    #[must_use]
    pub fn suspend(f: impl Fn() -> RawEffect + Send + Sync + 'static) -> Self {
        Self::with_fiber(move |_| f())
    }

    /// The effect `f` builds from the running fiber.
    #[must_use]
    pub fn with_fiber(f: impl Fn(&CurrentFiber<'_>) -> RawEffect + Send + Sync + 'static) -> Self {
        Self::new(Op::WithFiber(Arc::new(f)))
    }

    /// Success with the running fiber's [`RawContext`].
    #[must_use]
    pub fn context() -> Self {
        Self::with_fiber(|fiber| Self::once(RawExit::Success(RawValue::owned(fiber.context()))))
    }

    /// An asynchronous effect: `f` starts the work each time the effect runs, and the fiber waits
    /// for its future. In an interruptible region interruption drops the future and runs its
    /// canceler; in an uninterruptible region the fiber waits for the future to finish.
    #[must_use]
    pub fn async_with(f: impl Fn(&CurrentFiber<'_>) -> AsyncStart + Send + Sync + 'static) -> Self {
        Self::new(Op::Async(Arc::new(f)))
    }

    /// Awaits the future `f` returns, created anew each time the effect runs.
    #[must_use]
    pub fn from_future<F, Fut>(f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = RawExit> + Send + 'static,
    {
        Self::async_with(move |_| AsyncStart::new(f()))
    }

    /// A generator: the future `f` returns yields effects through its [`GenSlot`], and the fiber
    /// runs each one and resumes the future with its value. A yielded effect's failure ends the
    /// generator, dropping its future. Awaiting anything other than a yield is a
    /// [`RawAwaitInsideEffectGenDefect`](crate::RawAwaitInsideEffectGenDefect) defect.
    #[must_use]
    pub fn generator<F, Fut>(f: F) -> Self
    where
        F: Fn(GenSlot) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = RawExit> + Send + 'static,
    {
        Self::new(Op::Gen(Arc::new(move |slot| Box::pin(f(slot)))))
    }

    /// Lets other fibers and tasks run before continuing.
    #[must_use]
    pub fn yield_now() -> Self {
        Self::new(Op::YieldNow)
    }

    /// Never completes; only interruption ends it.
    #[must_use]
    pub fn never() -> Self {
        Self::async_with(|_| AsyncStart::new(std::future::pending()))
    }

    /// Runs `self`, then the effect `next` builds from its value.
    #[must_use]
    pub fn flat_map(self, next: impl Fn(RawValue) -> RawEffect + Send + Sync + 'static) -> Self {
        Self::new(Op::FlatMap(self, Arc::new(next)))
    }

    /// Runs `self` and transforms its value with `f`.
    #[must_use]
    pub fn map(self, f: impl Fn(RawValue) -> RawValue + Send + Sync + 'static) -> Self {
        Self::new(Op::Map(self, Arc::new(f)))
    }

    /// Runs `self`, then `that`, keeping the value of `that`.
    #[must_use]
    pub fn zip_right(self, that: RawEffect) -> Self {
        self.flat_map(move |_| that.clone())
    }

    /// Runs `self`, then the effect the matching handler builds from its cause or value.
    #[must_use]
    pub fn fold_cause(
        self,
        on_failure: impl Fn(RawCause) -> RawEffect + Send + Sync + 'static,
        on_success: impl Fn(RawValue) -> RawEffect + Send + Sync + 'static,
    ) -> Self {
        Self::new(Op::Fold {
            effect: self,
            on_failure: Some(Arc::new(on_failure)),
            on_success: Some(Arc::new(on_success)),
        })
    }

    /// Runs `self`, recovering from any failure with the effect `on_failure` builds. Handlers do
    /// not run when an interruptible fiber is interrupted.
    #[must_use]
    pub fn catch_cause(
        self,
        on_failure: impl Fn(RawCause) -> RawEffect + Send + Sync + 'static,
    ) -> Self {
        Self::new(Op::Fold {
            effect: self,
            on_failure: Some(Arc::new(on_failure)),
            on_success: None,
        })
    }

    /// Runs `self` in an interruptible region.
    #[must_use]
    pub fn interruptible(self) -> Self {
        Self::new(Op::SetInterruptible(self, true))
    }

    /// Runs `self` in an uninterruptible region; interruption requested meanwhile takes effect
    /// when the region ends.
    #[must_use]
    pub fn uninterruptible(self) -> Self {
        Self::new(Op::SetInterruptible(self, false))
    }

    /// Runs the effect `f` builds in an uninterruptible region; `f` receives a [`Restore`] that
    /// runs an effect with the interruptibility enclosing this region.
    #[must_use]
    pub fn uninterruptible_mask(f: impl Fn(Restore) -> RawEffect + Send + Sync + 'static) -> Self {
        Self::with_fiber(move |fiber| {
            f(Restore { interruptible: fiber.is_interruptible() }).uninterruptible()
        })
    }

    /// Runs `self` with the context `f` derives from the current one, restoring it afterwards.
    #[must_use]
    pub fn locally(self, f: impl Fn(&RawContext) -> RawContext + Send + Sync + 'static) -> Self {
        Self::new(Op::Locally(self, Arc::new(f)))
    }

    /// Runs `self` with `context` merged over the current context.
    #[must_use]
    pub fn provide_context(self, context: RawContext) -> Self {
        self.locally(move |current| current.merge(&context))
    }

    /// Runs `self`, then, uninterruptibly, the effect `f` builds from its exit, whatever it was.
    /// The result is `self`'s exit; a failing finalizer adds its cause to it.
    #[must_use]
    pub fn on_exit(self, f: impl Fn(&RawExit) -> RawEffect + Send + Sync + 'static) -> Self {
        Self::new(Op::OnExit(self, Arc::new(f)))
    }

    /// Runs `finalizer` after `self`, uninterruptibly, however `self` ends.
    #[must_use]
    pub fn ensuring(self, finalizer: RawEffect) -> Self {
        self.on_exit(move |_| finalizer.clone())
    }

    /// Runs `self` inside the span `name`; failures passing out of it record the span.
    #[must_use]
    pub fn with_span(self, name: impl Into<Arc<str>>) -> Self {
        Self::new(Op::Span(self, name.into()))
    }

    pub(crate) fn take_once(cell: &Mutex<Option<RawExit>>) -> RawExit {
        lock(cell)
            .take()
            .unwrap_or_else(|| RawExit::die(Defect::new("a single-use effect ran more than once")))
    }
}

impl fmt::Debug for RawEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match &*self.0 {
            Op::Sync(_) => "Sync",
            Op::Once(_) => "Once",
            Op::WithFiber(_) => "WithFiber",
            Op::FlatMap(..) => "FlatMap",
            Op::Map(..) => "Map",
            Op::Fold { .. } => "Fold",
            Op::Async(_) => "Async",
            Op::Gen(_) => "Gen",
            Op::SetInterruptible(..) => "SetInterruptible",
            Op::Locally(..) => "Locally",
            Op::OnExit(..) => "OnExit",
            Op::Span(..) => "Span",
            Op::YieldNow => "YieldNow",
        };
        f.debug_tuple("RawEffect").field(&kind).finish()
    }
}
