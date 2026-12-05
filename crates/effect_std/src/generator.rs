use std::fmt;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use effect_rt::{
    Effect as RawEffect, Exit as RawExit, Failure as RawFailure, GenSlot, GenYield,
    Value as RawValue,
};

use crate::effect::Effect;
use crate::requirements::{Has, Service};

/// Runs effects from inside a generator built by [`Effect::generator`].
///
/// Each yield runs an effect on the generator's fiber and resumes with its value; a failure ends
/// the generator with that failure, dropping its locals. Every effect yielded must share the
/// generator's failure type `E` and environment `R`: convert others with
/// [`map_error`](crate::Effectful::map_error) and [`widen`](crate::Effectful::widen).
pub struct Yielder<E, R> {
    slot: GenSlot,
    _marker: PhantomData<fn(&R) -> E>,
}

impl<E, R> Yielder<E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs `effect` and resumes with its value.
    pub fn run<Eff: crate::Effectful<Failure = E, Requirements = R, Scope = crate::Unscoped>>(
        &self,
        effect: Eff,
    ) -> YieldEffect<Eff::Success> {
        YieldEffect { inner: self.slot.yield_effect(effect.into_raw()), _marker: PhantomData }
    }

    /// Resumes with the service `S` from the environment.
    pub fn service<S: Service + ?Sized>(&self) -> YieldEffect<Arc<S>>
    where
        R: Has<S>,
    {
        self.run(Effect::<(), E, R>::service::<S>())
    }
}

impl<E, R> fmt::Debug for Yielder<E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Yielder").finish_non_exhaustive()
    }
}

/// A pending yield from a generator; resolves to the yielded effect's value.
#[must_use = "a yield does nothing until the generator awaits it"]
pub struct YieldEffect<A> {
    inner: GenYield,
    _marker: PhantomData<fn() -> A>,
}

impl<A> YieldEffect<A> {
    pub(crate) fn new(inner: GenYield) -> Self {
        Self { inner, _marker: PhantomData }
    }
}

impl<A: 'static> Future for YieldEffect<A> {
    type Output = A;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<A> {
        match Pin::new(&mut self.inner).poll(cx) {
            Poll::Pending => Poll::Pending,
            // The runtime resumes a yield with the value of the typed effect it yielded, so a
            // mismatch is a bug in this crate; the generator driver turns the panic into a defect.
            Poll::Ready(value) => match value.take::<A>() {
                Ok(value) => Poll::Ready(value),
                Err(defect) => panic!("{defect}"),
            },
        }
    }
}

impl<A> fmt::Debug for YieldEffect<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("YieldEffect").field(&self.inner).finish()
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Builds an effect from sequential Rust code: `f` receives a [`Yielder`] and returns a future
    /// that yields effects and ends with the result. The fiber polls the future synchronously,
    /// so pure steps never suspend the Tokio task, and Rust's own control flow — `?`, `match`,
    /// loops, borrows, `Drop` — works unchanged. Awaiting anything but a yield is a
    /// [`RawAwaitInsideEffectGenDefect`](effect_rt::RawAwaitInsideEffectGenDefect) defect.
    ///
    /// The `effect!` macro and `#[effect_fn]` write the closure for you. Rust 2024 reserves
    /// `gen`, so this is `generator` where Effect says `gen`.
    ///
    /// ```
    /// use effect_std::{Effect, Effectful};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let total: Effect<u32, String> = Effect::generator(|y| async move {
    ///     let a = y.run(Effect::succeed(20)).await;
    ///     let b = y.run(Effect::succeed(22)).await;
    ///     if a + b > 100 {
    ///         return Err(String::from("too large"));
    ///     }
    ///     Ok(a + b)
    /// });
    /// assert_eq!(total.run().await.ok(), Some(42));
    /// # });
    /// ```
    pub fn generator<F, Fut>(f: F) -> Self
    where
        F: Fn(Yielder<E, R>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<A, E>> + Send + 'static,
    {
        Self::from_raw_unchecked(RawEffect::generator(move |slot| {
            let body = f(Yielder { slot, _marker: PhantomData });
            async move {
                match body.await {
                    Ok(value) => RawExit::Success(RawValue::owned(value)),
                    Err(error) => RawExit::fail(RawFailure::new(error)),
                }
            }
        }))
    }
}
