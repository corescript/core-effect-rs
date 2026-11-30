use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;

use effect_rt::{Defect, FiberId, RawCause, RawDeferred, RawEffect};

use crate::cause::Cause;
use crate::convert::succeed_once;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::primitives::raw::sync;
use crate::requirements::NoRequirements;

/// A single-assignment cell fibers can wait on: Effect's `Deferred`.
///
/// A deferred completes once — with a value, a failure, or an effect — and every fiber awaiting
/// it then receives a clone of the outcome. Later completions report `false` and change nothing.
/// Waiting is interruptible. Clones share the cell.
///
/// ```
/// use effect_std::{Deferred, Effect};
///
/// # tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
/// let deferred = Deferred::<u8, String>::make_unsafe();
/// let program: Effect<u8, String> = deferred.succeed(7).zip_right(deferred.await_());
/// assert_eq!(program.run().await.ok(), Some(7));
/// # });
/// ```
pub struct Deferred<A, E = Infallible> {
    raw: RawDeferred,
    _marker: PhantomData<fn() -> Result<A, E>>,
}

impl<A, E> Deferred<A, E>
where
    A: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// An effect that creates an incomplete deferred.
    #[must_use]
    pub fn make<E2, R>() -> Effect<Self, E2, R> {
        sync(Self::make_unsafe)
    }

    /// An incomplete deferred, created outside any effect.
    #[must_use]
    pub fn make_unsafe() -> Self {
        Self { raw: RawDeferred::new(), _marker: PhantomData }
    }

    /// Waits, interruptibly, for the deferred to complete, then succeeds or fails with its
    /// outcome.
    #[must_use]
    pub fn await_<R>(&self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.await_())
    }

    /// Succeeds with the deferred's outcome if it has completed, without waiting.
    #[must_use]
    pub fn poll<E2, R>(&self) -> Effect<Option<Exit<A, E>>, E2, R>
    where
        E2: Send + Sync + 'static,
        R: 'static,
    {
        let raw = self.raw.clone();
        Effect::from_raw_unchecked(RawEffect::suspend(move || match raw.poll_unsafe() {
            None => succeed_once(None::<Exit<A, E>>),
            Some(completion) => {
                Effect::<A, E, R>::from_raw_unchecked(completion).exit::<E2>().map(Some).into_raw()
            }
        }))
    }

    /// Succeeds with whether the deferred has completed.
    #[must_use]
    pub fn is_done<E2, R>(&self) -> Effect<bool, E2, R> {
        let raw = self.raw.clone();
        sync(move || raw.is_done_unsafe())
    }

    /// Completes the deferred with `value`; succeeds with whether this completed it.
    #[must_use]
    pub fn succeed<E2, R>(&self, value: A) -> Effect<bool, E2, R> {
        self.complete_raw(Effect::<A, E>::succeed(value).into_raw())
    }

    /// Completes the deferred with the failure `error`; succeeds with whether this completed it.
    #[must_use]
    pub fn fail<E2, R>(&self, error: E) -> Effect<bool, E2, R> {
        self.complete_raw(Effect::<A, E>::fail(error).into_raw())
    }

    /// Completes the deferred with `cause`; succeeds with whether this completed it.
    #[must_use]
    pub fn fail_cause<E2, R>(&self, cause: Cause<E>) -> Effect<bool, E2, R> {
        self.complete_raw(Effect::<A, E>::fail_cause(cause).into_raw())
    }

    /// Completes the deferred with the defect `defect`; succeeds with whether this completed it.
    #[must_use]
    pub fn die<E2, R>(&self, defect: Defect) -> Effect<bool, E2, R> {
        self.complete_raw(Effect::<A, E>::die(defect).into_raw())
    }

    /// Completes the deferred with interruption by the running fiber; succeeds with whether this
    /// completed it.
    #[must_use]
    pub fn interrupt<E2, R>(&self) -> Effect<bool, E2, R> {
        let raw = self.raw.clone();
        Effect::from_raw_unchecked(RawEffect::with_fiber(move |fiber| {
            raw.complete_with(RawEffect::fail_cause(RawCause::interrupt(Some(fiber.id()))))
        }))
    }

    /// Completes the deferred with interruption by `fiber_id`; succeeds with whether this
    /// completed it.
    #[must_use]
    pub fn interrupt_with<E2, R>(&self, fiber_id: FiberId) -> Effect<bool, E2, R> {
        self.complete_raw(RawEffect::fail_cause(RawCause::interrupt(Some(fiber_id))))
    }

    /// Completes the deferred with `exit`; succeeds with whether this completed it.
    #[must_use]
    pub fn done<E2, R>(&self, exit: Exit<A, E>) -> Effect<bool, E2, R> {
        self.complete_raw(Effect::<A, E>::from_exit(exit).into_raw())
    }

    /// Completes the deferred with `exit` outside any effect; returns whether this completed it.
    pub fn done_unsafe(&self, exit: Exit<A, E>) -> bool {
        self.raw.complete_with_unsafe(Effect::<A, E>::from_exit(exit).into_raw())
    }

    /// Runs `effect`, unless the deferred is already complete, and completes the deferred with
    /// its exit, so every waiter sees the same outcome; interrupting the effect completes the
    /// deferred with that interruption. Succeeds with whether this completed it.
    #[must_use]
    pub fn complete<E2, R>(&self, effect: Effect<A, E, R>) -> Effect<bool, E2, R>
    where
        E2: Send + Sync + 'static,
        R: 'static,
    {
        let deferred = self.clone();
        let completing = Effect::uninterruptible_mask(move |restore| {
            let deferred = deferred.clone();
            restore.apply(effect.clone()).exit::<E2>().flat_map(move |exit| deferred.done(exit))
        });
        let raw = self.raw.clone();
        Effect::suspend(move || {
            if raw.is_done_unsafe() { Effect::succeed(false) } else { completing.clone() }
        })
    }

    /// Completes the deferred with `effect` itself, which each waiter runs anew; succeeds with
    /// whether this completed it.
    #[must_use]
    pub fn complete_with<E2, R>(
        &self,
        effect: Effect<A, E, NoRequirements>,
    ) -> Effect<bool, E2, R> {
        self.complete_raw(effect.into_raw())
    }
}

impl<A, E> Deferred<A, E> {
    /// Completes the deferred with `completion`, the effect every waiter runs.
    fn complete_raw<E2, R>(&self, completion: RawEffect) -> Effect<bool, E2, R> {
        Effect::from_raw_unchecked(self.raw.complete_with(completion))
    }
}

impl<A, E> Clone for Deferred<A, E> {
    fn clone(&self) -> Self {
        Self { raw: self.raw.clone(), _marker: PhantomData }
    }
}

impl<A, E> fmt::Debug for Deferred<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Deferred").field(&self.raw).finish()
    }
}
