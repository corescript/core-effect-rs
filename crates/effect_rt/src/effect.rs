use std::fmt;
use std::mem;
use std::sync::{Arc, LazyLock, Mutex};

use crate::cause::Cause;
use crate::context::Context;
use crate::defect::Defect;
use crate::exit::Exit;
use crate::fiber::CurrentFiber;
use crate::generator::GenSlot;
use crate::sync::{BoxFuture, lock};
use crate::value::Value;

pub(crate) type SuccessFn = Arc<dyn Fn(Value) -> Effect + Send + Sync>;
pub(crate) type FailureFn = Arc<dyn Fn(Cause) -> Effect + Send + Sync>;
pub(crate) type MapFn = Arc<dyn Fn(Value) -> Value + Send + Sync>;
pub(crate) type ExitFn = Arc<dyn Fn(&Exit) -> Effect + Send + Sync>;
pub(crate) type FiberFn = Arc<dyn Fn(&CurrentFiber<'_>) -> Effect + Send + Sync>;
pub(crate) type AsyncFn = Arc<dyn Fn(&CurrentFiber<'_>) -> AsyncStart + Send + Sync>;
pub(crate) type GenFn = Arc<dyn Fn(GenSlot) -> BoxFuture<Exit> + Send + Sync>;
pub(crate) type ContextFn = Arc<dyn Fn(&Context) -> Context + Send + Sync>;

/// The primitive instructions the run loop interprets.
pub(crate) enum Op {
    Sync(Arc<dyn Fn() -> Exit + Send + Sync>),
    Once(Mutex<Option<Exit>>),
    WithFiber(FiberFn),
    FlatMap(Effect, SuccessFn),
    Map(Effect, MapFn),
    Fold { effect: Effect, on_failure: Option<FailureFn>, on_success: Option<SuccessFn> },
    Async(AsyncFn),
    Gen(GenFn),
    SetInterruptible(Effect, bool),
    Locally(Effect, ContextFn),
    OnExit(Effect, ExitFn),
    Span(Effect, Arc<str>),
    YieldNow,
}

impl Op {
    fn child_mut(&mut self) -> Option<&mut Effect> {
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
        let mut pending = vec![mem::replace(child, Effect::placeholder())];
        while let Some(Effect(op)) = pending.pop() {
            if let Ok(mut op) = Arc::try_unwrap(op)
                && let Some(child) = op.child_mut()
            {
                pending.push(mem::replace(child, Effect::placeholder()));
            }
        }
    }
}

/// How an asynchronous effect starts: the future the fiber awaits, and the effect to run if the
/// fiber is interrupted while waiting.
pub struct AsyncStart {
    pub(crate) future: BoxFuture<Exit>,
    pub(crate) on_interrupt: Option<Effect>,
}

impl AsyncStart {
    /// Waits for `future`; interruption drops it.
    #[must_use]
    pub fn new(future: impl Future<Output = Exit> + Send + 'static) -> Self {
        Self { future: Box::pin(future), on_interrupt: None }
    }

    /// Runs `canceler`, uninterruptibly, when interruption drops the future.
    #[must_use]
    pub fn on_interrupt(mut self, canceler: Effect) -> Self {
        self.on_interrupt = Some(canceler);
        self
    }
}

impl fmt::Debug for AsyncStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncStart").field("has_canceler", &self.on_interrupt.is_some()).finish()
    }
}

/// Restores the interruptibility that enclosed an [`Effect::uninterruptible_mask`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restore {
    interruptible: bool,
}

impl Restore {
    /// `effect`, run with the enclosing region's interruptibility.
    pub fn apply(self, effect: Effect) -> Effect {
        Effect::new(Op::SetInterruptible(effect, self.interruptible))
    }
}

/// A lazy, immutable, type-erased description of an effectful computation.
///
/// A `Effect` does nothing until a fiber runs it, and it can run any number of times. Clones
/// share the description. The typed `effect_std::Effect` wraps one.
///
/// ```
/// use effect_rt::{Context, Effect, Exit, Value};
///
/// let effect = Effect::from_fn(|| Exit::Success(Value::owned(20_u32)))
///     .map(|value| Value::owned(value.take::<u32>().unwrap_or_default() + 22));
///
/// let exit = effect_rt::run_sync(effect, Context::empty());
/// assert!(matches!(exit, Exit::Success(value) if value.downcast_ref::<u32>() == Some(&42)));
/// ```
#[derive(Clone)]
#[must_use = "an effect does nothing until a fiber runs it"]
pub struct Effect(pub(crate) Arc<Op>);

impl Effect {
    pub(crate) fn new(op: Op) -> Self {
        Self(Arc::new(op))
    }

    fn placeholder() -> Self {
        static PLACEHOLDER: LazyLock<Effect> = LazyLock::new(|| Effect::new(Op::YieldNow));
        PLACEHOLDER.clone()
    }

    /// An effect that calls `f` each time it runs and ends with its exit.
    pub fn from_fn(f: impl Fn() -> Exit + Send + Sync + 'static) -> Self {
        Self::new(Op::Sync(Arc::new(f)))
    }

    /// Success with `()`.
    pub fn unit() -> Self {
        static UNIT: LazyLock<Effect> = LazyLock::new(|| Effect::from_fn(Exit::unit));
        UNIT.clone()
    }

    /// Ends with `exit` the first time it runs; any later run dies, since the exit's values have
    /// moved out.
    pub fn once(exit: Exit) -> Self {
        Self::new(Op::Once(Mutex::new(Some(exit))))
    }

    /// Failure with `cause`, cloned for each run.
    pub fn fail_cause(cause: Cause) -> Self {
        Self::from_fn(move || Exit::Failure(cause.clone()))
    }

    /// Failure with a defect.
    pub fn die(defect: Defect) -> Self {
        Self::fail_cause(Cause::die(defect))
    }

    /// Interrupts the running fiber, as if the fiber interrupted itself.
    pub fn interrupt() -> Self {
        Self::with_fiber(|fiber| Self::fail_cause(Cause::interrupt(Some(fiber.id()))))
    }

    /// The effect `f` returns, built anew each time it runs.
    pub fn suspend(f: impl Fn() -> Effect + Send + Sync + 'static) -> Self {
        Self::with_fiber(move |_| f())
    }

    /// The effect `f` builds from the running fiber.
    pub fn with_fiber(f: impl Fn(&CurrentFiber<'_>) -> Effect + Send + Sync + 'static) -> Self {
        Self::new(Op::WithFiber(Arc::new(f)))
    }

    /// Success with the running fiber's [`Context`].
    pub fn context() -> Self {
        Self::with_fiber(|fiber| Self::once(Exit::Success(Value::owned(fiber.context()))))
    }

    /// An asynchronous effect: `f` starts the work each time the effect runs, and the fiber waits
    /// for its future. In an interruptible region interruption drops the future and runs its
    /// canceler; in an uninterruptible region the fiber waits for the future to finish.
    pub fn async_with(f: impl Fn(&CurrentFiber<'_>) -> AsyncStart + Send + Sync + 'static) -> Self {
        Self::new(Op::Async(Arc::new(f)))
    }

    /// Awaits the future `f` returns, created anew each time the effect runs.
    pub fn from_future<F, Fut>(f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Exit> + Send + 'static,
    {
        Self::async_with(move |_| AsyncStart::new(f()))
    }

    /// A generator: the future `f` returns yields effects through its [`GenSlot`], and the fiber
    /// runs each one and resumes the future with its value. A yielded effect's failure ends the
    /// generator, dropping its future. Awaiting anything other than a yield is a
    /// [`RawAwaitInsideEffectGenDefect`](crate::RawAwaitInsideEffectGenDefect) defect.
    pub fn generator<F, Fut>(f: F) -> Self
    where
        F: Fn(GenSlot) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Exit> + Send + 'static,
    {
        Self::new(Op::Gen(Arc::new(move |slot| Box::pin(f(slot)))))
    }

    /// Lets other fibers and tasks run before continuing.
    pub fn yield_now() -> Self {
        Self::new(Op::YieldNow)
    }

    /// Never completes; only interruption ends it.
    pub fn never() -> Self {
        Self::async_with(|_| AsyncStart::new(std::future::pending()))
    }

    /// Runs `self`, then the effect `next` builds from its value.
    pub fn flat_map(self, next: impl Fn(Value) -> Effect + Send + Sync + 'static) -> Self {
        Self::new(Op::FlatMap(self, Arc::new(next)))
    }

    /// Runs `self` and transforms its value with `f`.
    pub fn map(self, f: impl Fn(Value) -> Value + Send + Sync + 'static) -> Self {
        Self::new(Op::Map(self, Arc::new(f)))
    }

    /// Runs `self`, then `that`, keeping the value of `that`.
    pub fn zip_right(self, that: Effect) -> Self {
        self.flat_map(move |_| that.clone())
    }

    /// Runs `self`, then the effect the matching handler builds from its cause or value.
    pub fn fold_cause(
        self,
        on_failure: impl Fn(Cause) -> Effect + Send + Sync + 'static,
        on_success: impl Fn(Value) -> Effect + Send + Sync + 'static,
    ) -> Self {
        Self::new(Op::Fold {
            effect: self,
            on_failure: Some(Arc::new(on_failure)),
            on_success: Some(Arc::new(on_success)),
        })
    }

    /// Runs `self`, recovering from any failure with the effect `on_failure` builds. Handlers do
    /// not run when an interruptible fiber is interrupted.
    pub fn catch_cause(self, on_failure: impl Fn(Cause) -> Effect + Send + Sync + 'static) -> Self {
        Self::new(Op::Fold {
            effect: self,
            on_failure: Some(Arc::new(on_failure)),
            on_success: None,
        })
    }

    /// Runs `self` in an interruptible region.
    pub fn interruptible(self) -> Self {
        Self::new(Op::SetInterruptible(self, true))
    }

    /// Runs `self` in an uninterruptible region; interruption requested meanwhile takes effect
    /// when the region ends.
    pub fn uninterruptible(self) -> Self {
        Self::new(Op::SetInterruptible(self, false))
    }

    /// Runs the effect `f` builds in an uninterruptible region; `f` receives a [`Restore`] that
    /// runs an effect with the interruptibility enclosing this region.
    pub fn uninterruptible_mask(f: impl Fn(Restore) -> Effect + Send + Sync + 'static) -> Self {
        Self::with_fiber(move |fiber| {
            f(Restore { interruptible: fiber.is_interruptible() }).uninterruptible()
        })
    }

    /// Runs `self` with the context `f` derives from the current one, restoring it afterwards.
    pub fn locally(self, f: impl Fn(&Context) -> Context + Send + Sync + 'static) -> Self {
        Self::new(Op::Locally(self, Arc::new(f)))
    }

    /// Runs `self` with `context` merged over the current context.
    pub fn provide_context(self, context: Context) -> Self {
        self.locally(move |current| current.merge(&context))
    }

    /// Runs `self`, then, uninterruptibly, the effect `f` builds from its exit, whatever it was.
    /// The result is `self`'s exit; a failing finalizer adds its cause to it.
    pub fn on_exit(self, f: impl Fn(&Exit) -> Effect + Send + Sync + 'static) -> Self {
        Self::new(Op::OnExit(self, Arc::new(f)))
    }

    /// Runs `finalizer` after `self`, uninterruptibly, however `self` ends.
    pub fn ensuring(self, finalizer: Effect) -> Self {
        self.on_exit(move |_| finalizer.clone())
    }

    /// Runs `self` inside the span `name`; failures passing out of it record the span.
    pub fn with_span(self, name: impl Into<Arc<str>>) -> Self {
        Self::new(Op::Span(self, name.into()))
    }

    pub(crate) fn take_once(cell: &Mutex<Option<Exit>>) -> Exit {
        lock(cell)
            .take()
            .unwrap_or_else(|| Exit::die(Defect::new("a single-use effect ran more than once")))
    }
}

impl fmt::Debug for Effect {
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
        f.debug_tuple("Effect").field(&kind).finish()
    }
}
