mod combinators;
mod concurrency;
mod errors;
mod lifecycle;
mod run;

use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use effect_rt::{
    AsyncStart, Cause as RawCause, Defect, Effect as RawEffect, Exit as RawExit,
    Failure as RawFailure, Reason as RawReason, Value as RawValue,
};
use tokio::sync::oneshot;

pub(crate) use combinators::both;
pub use concurrency::TimeoutError;
pub(crate) use errors::reject_failures;
pub use lifecycle::Restore;
pub(crate) use lifecycle::borrow_exit;
pub use run::RunError;

use crate::cause::Cause;
use crate::context::{Context, Reference, reference_value};
use crate::convert::{checked, exit_to_raw, fail_once, mismatch, succeed_once};
use crate::exit::Exit;
use crate::requirements::{Has, NoRequirements, Service};

/// A lazy description of an effectful computation that succeeds with an `A`, fails with an `E`,
/// and requires the environment `R`.
///
/// - `A` is the success value.
/// - `E` is the typed failure; [`Infallible`] when the effect cannot fail.
/// - `R` is the environment: [`NoRequirements`], or a type whose [`Has`] bounds name the services
///   the effect needs. Effects written generically over `R` combine their requirements
///   automatically; only effects whose `R` is `NoRequirements` can run.
///
/// An effect does nothing until it runs, and it can run any number of times. All three
/// parameters are compile-time only: an `Effect` is an [`effect_rt::Effect`] plus a marker.
///
/// ```
/// use effect_std::{Effect, Effectful};
///
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let total: Effect<u32, String> = Effect::succeed(20).flat_map(|n| Effect::succeed(n * 2 + 2));
/// assert_eq!(total.run().await.ok(), Some(42));
/// # });
/// ```
#[must_use = "effects do nothing until run"]
pub struct Effect<A, E = Infallible, R = NoRequirements> {
    raw: RawEffect,
    _marker: Variance<A, E, R>,
}

/// Contravariant in the environment, covariant in the value and failure, and `Send + Sync`
/// whatever the parameters, since an effect stores none of them.
pub(crate) type Variance<A, E, R> = PhantomData<fn(&R) -> Result<A, E>>;

impl<A, E, R> Effect<A, E, R> {
    pub(crate) fn from_raw_unchecked(raw: RawEffect) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The erased effect, for interop with `effect_rt`.
    pub fn into_raw(self) -> RawEffect {
        self.raw
    }

    /// Borrows the erased effect.
    #[must_use = "the returned runtime computation is borrowed for interop"]
    pub fn as_raw(&self) -> &RawEffect {
        &self.raw
    }

    pub(crate) fn retype<A2, E2, R2>(self) -> Effect<A2, E2, R2> {
        Effect::from_raw_unchecked(self.raw)
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Asserts that `raw` succeeds with an `A` and fails with `E`s.
    ///
    /// The assertion is checked when the effect runs: a value or failure of another type becomes
    /// a [`TypeMismatchDefect`](effect_rt::TypeMismatchDefect) defect.
    pub fn from_raw(raw: RawEffect) -> Self {
        Self::from_raw_unchecked(raw.fold_cause(
            |cause| RawEffect::once(RawExit::Failure(check_failures::<E>(cause))),
            |value| RawEffect::once(checked::<A>(value)),
        ))
    }

    /// Succeeds with `value`, cloned for each run.
    pub fn succeed(value: A) -> Self
    where
        A: Clone + Sync,
    {
        Self::sync(move || value.clone())
    }

    /// Succeeds with `value` the first time it runs; later runs die, because the value has moved
    /// out. For values that are not `Clone`, such as files and sockets.
    pub fn succeed_once(value: A) -> Self {
        Self::from_raw_unchecked(succeed_once(value))
    }

    /// Fails with `error`, cloned for each run.
    pub fn fail(error: E) -> Self
    where
        E: Clone,
    {
        Self::fail_sync(move || error.clone())
    }

    /// Fails with the error `f` computes each time the effect runs.
    pub fn fail_sync(f: impl Fn() -> E + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::from_fn(move || RawExit::fail(RawFailure::new(f()))))
    }

    /// Fails with `cause`, cloned for each run.
    pub fn fail_cause(cause: Cause<E>) -> Self
    where
        E: Clone,
    {
        Self::from_raw_unchecked(RawEffect::suspend(move || fail_once(cause.clone())))
    }

    /// Dies with `defect`: an unexpected failure outside the typed channel.
    pub fn die(defect: Defect) -> Self {
        Self::from_raw_unchecked(RawEffect::die(defect))
    }

    /// Succeeds with the value `f` computes each time the effect runs; a panic in `f` becomes a
    /// defect.
    pub fn sync(f: impl Fn() -> A + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::from_fn(move || RawExit::Success(RawValue::owned(f()))))
    }

    /// Succeeds or fails with the result `f` computes each time the effect runs.
    pub fn try_sync(f: impl Fn() -> Result<A, E> + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::from_fn(move || match f() {
            Ok(value) => RawExit::Success(RawValue::owned(value)),
            Err(error) => RawExit::fail(RawFailure::new(error)),
        }))
    }

    /// The effect `f` builds, anew each time the effect runs.
    pub fn suspend(f: impl Fn() -> Self + Send + Sync + 'static) -> Self {
        Self::from_raw_unchecked(RawEffect::suspend(move || f().raw))
    }

    /// Succeeds or fails with `result`, cloned for each run.
    pub fn from_result(result: Result<A, E>) -> Self
    where
        A: Clone + Sync,
        E: Clone,
    {
        Self::try_sync(move || result.clone())
    }

    /// Succeeds with the value of `option`, or fails with the error `or_else` computes when it
    /// is `None`.
    pub fn from_option(option: Option<A>, or_else: impl Fn() -> E + Send + Sync + 'static) -> Self
    where
        A: Clone + Sync,
    {
        Self::try_sync(move || option.clone().ok_or_else(&or_else))
    }

    /// Ends with `exit`, cloned for each run.
    pub fn from_exit(exit: Exit<A, E>) -> Self
    where
        A: Clone + Sync,
        E: Clone,
    {
        Self::from_raw_unchecked(RawEffect::suspend(move || {
            RawEffect::once(exit_to_raw(exit.clone()))
        }))
    }

    /// Awaits the future `f` creates, anew each time the effect runs. Interruption drops the
    /// future.
    pub fn from_future<F, Fut>(f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = A> + Send + 'static,
    {
        Self::from_raw_unchecked(RawEffect::from_future(move || {
            let future = f();
            async move { RawExit::Success(RawValue::owned(future.await)) }
        }))
    }

    /// Awaits the fallible future `f` creates, anew each time the effect runs.
    pub fn from_try_future<F, Fut>(f: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<A, E>> + Send + 'static,
    {
        Self::from_raw_unchecked(RawEffect::from_future(move || {
            let future = f();
            async move {
                match future.await {
                    Ok(value) => RawExit::Success(RawValue::owned(value)),
                    Err(error) => RawExit::fail(RawFailure::new(error)),
                }
            }
        }))
    }

    /// Bridges a callback API: `register` receives a [`Resume`] to complete the effect with, and
    /// may return a canceler that runs, uninterruptibly, if the fiber is interrupted first.
    /// The canceler has the same environment `R` as the registered effect.
    pub fn async_callback(
        register: impl Fn(Resume<A, E>) -> Option<Effect<(), Infallible, R>> + Send + Sync + 'static,
    ) -> Self {
        Self::from_raw_unchecked(RawEffect::async_with(move |_| {
            let (sender, receiver) = oneshot::channel();
            let canceler = register(Resume {
                sender: Arc::new(Mutex::new(Some(sender))),
                _marker: PhantomData,
            });
            let start = AsyncStart::new(async move {
                receiver.await.unwrap_or_else(|_| {
                    RawExit::die(Defect::new("an async callback was dropped without resuming"))
                })
            });
            match canceler {
                Some(canceler) => start.on_interrupt(canceler.raw),
                None => start,
            }
        }))
    }

    /// Never completes; only interruption ends it.
    pub fn never() -> Self {
        Self::from_raw_unchecked(RawEffect::never())
    }

    /// Interrupts the running fiber.
    pub fn interrupt() -> Self {
        Self::from_raw_unchecked(RawEffect::interrupt())
    }

    /// Runs the effect `f` builds from the fiber's context.
    pub fn context_with(f: impl Fn(&Context<R>) -> Self + Send + Sync + 'static) -> Self
    where
        R: 'static,
    {
        Self::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            f(&Context::from_raw_unchecked(fiber.context())).raw
        }))
    }
}

impl<E, R> Effect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Succeeds with `()`.
    pub fn unit() -> Self {
        Self::from_raw_unchecked(RawEffect::unit())
    }

    /// Suspends the fiber for `duration` on the context's clock.
    pub fn sleep(duration: Duration) -> Self {
        Self::from_raw_unchecked(RawEffect::sleep(duration))
    }

    /// Lets other fibers and tasks run before continuing.
    pub fn yield_now() -> Self {
        Self::from_raw_unchecked(RawEffect::yield_now())
    }

    /// Succeeds with the service `S` from the environment, which `R` proves provides it.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use effect_std::{Effect, Effectful, Has, Service};
    ///
    /// struct Greeter(&'static str);
    /// impl Service for Greeter {
    ///     const ID: &'static str = "example/Greeter";
    /// }
    ///
    /// fn greeting<R: Has<Greeter>>() -> Effect<&'static str, std::convert::Infallible, R> {
    ///     Effect::service::<Greeter>().map(|greeter: Arc<Greeter>| greeter.0)
    /// }
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let provided = greeting().provide_service(Greeter("hello"));
    /// assert_eq!(provided.run().await.ok(), Some("hello"));
    /// # });
    /// ```
    pub fn service<S: Service + ?Sized>() -> Effect<Arc<S>, E, R>
    where
        R: Has<S>,
    {
        Effect::from_raw_unchecked(RawEffect::with_fiber(|fiber| {
            match fiber.context().get(S::ID).map(crate::context::stored_service::<S>) {
                Some(Some(service)) => succeed_once(Arc::clone(service)),
                Some(None) => {
                    RawEffect::die(mismatch::<Arc<S>>("another service under the same identifier"))
                }
                None => RawEffect::die(Defect::new(format!(
                    "the context lacks the service `{}` its environment requires",
                    S::ID
                ))),
            }
        }))
    }

    /// Succeeds with the value of the reference `Ref` in the fiber's context, or its default.
    pub fn reference<Ref: Reference>() -> Effect<Ref::Value, E, R> {
        Effect::from_raw_unchecked(RawEffect::with_fiber(|fiber| {
            succeed_once(reference_value::<Ref>(&fiber.context()))
        }))
    }
}

/// Completes an [`Effect::async_callback`] effect; only the first call has an effect.
pub struct Resume<A, E> {
    sender: Arc<Mutex<Option<oneshot::Sender<RawExit>>>>,
    _marker: PhantomData<fn(Result<A, E>)>,
}

impl<A: Send + 'static, E: Send + Sync + 'static> Resume<A, E> {
    /// Completes the effect with `exit`.
    pub fn exit(&self, exit: Exit<A, E>) {
        let sender = self.sender.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        if let Some(sender) = sender {
            // The effect may have been interrupted and stopped waiting; then the exit is unused.
            drop(sender.send(exit_to_raw(exit)));
        }
    }

    /// Completes the effect with `value`.
    pub fn succeed(&self, value: A) {
        self.exit(Exit::Success(value));
    }

    /// Completes the effect with the failure `error`.
    pub fn fail(&self, error: E) {
        self.exit(Exit::fail(error));
    }
}

impl<A, E> Clone for Resume<A, E> {
    fn clone(&self) -> Self {
        Self { sender: Arc::clone(&self.sender), _marker: PhantomData }
    }
}

impl<A, E> fmt::Debug for Resume<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Resume").finish_non_exhaustive()
    }
}

fn check_failures<E: 'static>(cause: RawCause) -> RawCause {
    let (reasons, annotations) = cause.into_parts();
    let reasons = reasons
        .into_iter()
        .map(|reason| match reason {
            RawReason::Fail(failure) if failure.downcast_ref::<E>().is_none() => {
                RawReason::Die(mismatch::<E>(failure.type_name()))
            }
            other => other,
        })
        .collect();
    RawCause::from_parts(reasons, annotations)
}

impl<A, E, R> Clone for Effect<A, E, R> {
    fn clone(&self) -> Self {
        Self::from_raw_unchecked(self.raw.clone())
    }
}

impl<A, E, R> fmt::Debug for Effect<A, E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Effect").field(&self.raw).finish()
    }
}

impl<A, E, R> From<Result<A, E>> for Effect<A, E, R>
where
    A: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
    R: 'static,
{
    fn from(result: Result<A, E>) -> Self {
        Self::from_result(result)
    }
}

impl<A, E, R> From<Exit<A, E>> for Effect<A, E, R>
where
    A: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
    R: 'static,
{
    fn from(exit: Exit<A, E>) -> Self {
        Self::from_exit(exit)
    }
}
