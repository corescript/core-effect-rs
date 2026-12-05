use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use effect_rt::{
    AsyncStart, Defect, Effect as RawEffect, Exit as RawExit, Fiber as RawFiber, FiberId,
    Value as RawValue,
};

use crate::convert::{exit_from_raw, exit_to_raw, succeed_once, typed};
use crate::effect::Effect;
use crate::exit::Exit;

/// A running or finished fiber whose effect succeeds with an `A` or fails with an `E`.
///
/// Joining moves the value out, so it works for any `A`; [`Fiber::into_shared`], or `From`,
/// makes a [`SharedFiber`] that many callers can join when `A` and `E` are `Clone`.
#[must_use = "a fiber's failure is lost unless it is joined, awaited, or interrupted"]
pub struct Fiber<A, E> {
    raw: Arc<RawFiber>,
    _marker: PhantomData<fn() -> Result<A, E>>,
}

impl<A, E> Fiber<A, E> {
    pub(crate) fn from_raw(raw: Arc<RawFiber>) -> Self {
        Self { raw, _marker: PhantomData }
    }

    /// The fiber's identifier.
    #[must_use]
    pub fn id(&self) -> FiberId {
        self.raw.id()
    }

    /// A cheap handle that can interrupt or observe the fiber without owning its result.
    #[must_use]
    pub fn interrupt_handle(&self) -> InterruptHandle {
        InterruptHandle(Arc::clone(&self.raw))
    }

    /// The erased fiber, for interop with `effect_rt`.
    #[must_use]
    pub fn into_raw(self) -> Arc<RawFiber> {
        self.raw
    }

    pub(crate) fn as_raw(&self) -> &Arc<RawFiber> {
        &self.raw
    }
}

impl<A, E> Fiber<A, E>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    /// Waits, interruptibly, for the fiber and succeeds with its [`Exit`].
    pub fn await_exit<E2, R>(self) -> Effect<Exit<A, E>, E2, R> {
        Effect::from_raw_unchecked(
            self.raw
                .await_exit()
                .flat_map(typed(|exit: RawExit| succeed_once(exit_from_raw::<A, E>(exit)))),
        )
    }

    /// Waits for the fiber, then succeeds with its value or fails with its cause.
    pub fn join<R>(self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(self.raw.join())
    }

    /// Interrupts the fiber on behalf of the running fiber, waits for it, and succeeds with its
    /// [`Exit`].
    pub fn interrupt<E2, R>(self) -> Effect<Exit<A, E>, E2, R> {
        Effect::from_raw_unchecked(
            self.raw
                .interrupt()
                .flat_map(typed(|exit: RawExit| succeed_once(exit_from_raw::<A, E>(exit)))),
        )
    }

    /// Interrupts the fiber on behalf of `by`, waits for it, and succeeds with its [`Exit`].
    pub fn interrupt_as<E2, R>(self, by: FiberId) -> Effect<Exit<A, E>, E2, R> {
        let fiber = self.raw;
        let interrupted = RawEffect::suspend(move || {
            fiber.interrupt_fork(Some(by));
            fiber.await_exit()
        });
        Effect::from_raw_unchecked(
            interrupted.flat_map(typed(|exit: RawExit| succeed_once(exit_from_raw::<A, E>(exit)))),
        )
    }

    /// Makes a fiber many callers can join.
    #[must_use]
    pub fn into_shared(self) -> SharedFiber<A, E>
    where
        A: Clone + Sync,
        E: Clone,
    {
        SharedFiber { raw: self.raw, exit: Arc::new(OnceLock::new()) }
    }
}

/// A fiber many callers can join, like [`Fiber::into_shared`].
impl<A, E> From<Fiber<A, E>> for SharedFiber<A, E>
where
    A: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    fn from(fiber: Fiber<A, E>) -> Self {
        fiber.into_shared()
    }
}

impl<A, E> fmt::Debug for Fiber<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Fiber").field(&self.raw).finish()
    }
}

/// A fiber many callers can join, each receiving a clone of its result.
pub struct SharedFiber<A, E> {
    raw: Arc<RawFiber>,
    exit: Arc<OnceLock<Exit<A, E>>>,
}

impl<A, E> SharedFiber<A, E>
where
    A: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// The fiber's identifier.
    #[must_use]
    pub fn id(&self) -> FiberId {
        self.raw.id()
    }

    /// Waits, interruptibly, for the fiber and succeeds with a clone of its [`Exit`].
    pub fn await_exit<E2, R>(&self) -> Effect<Exit<A, E>, E2, R> {
        let (fiber, exit) = (Arc::clone(&self.raw), Arc::clone(&self.exit));
        Effect::from_raw_unchecked(RawEffect::async_with(move |_| {
            let (fiber, exit) = (Arc::clone(&fiber), Arc::clone(&exit));
            AsyncStart::new(async move {
                fiber.wait().await;
                let exit = exit.get_or_init(|| {
                    fiber.take_exit().map_or_else(
                        || Exit::die(Defect::new("a shared fiber's exit was taken")),
                        exit_from_raw,
                    )
                });
                RawExit::Success(RawValue::owned(exit.clone()))
            })
        }))
    }

    /// Waits for the fiber, then succeeds with a clone of its value or fails with its cause.
    pub fn join<R>(&self) -> Effect<A, E, R> {
        Effect::from_raw_unchecked(
            self.await_exit::<E, R>()
                .into_raw()
                .flat_map(typed(|exit: Exit<A, E>| RawEffect::once(exit_to_raw(exit)))),
        )
    }

    /// A handle that can interrupt or observe the fiber.
    #[must_use]
    pub fn interrupt_handle(&self) -> InterruptHandle {
        InterruptHandle(Arc::clone(&self.raw))
    }
}

impl<A, E> Clone for SharedFiber<A, E> {
    fn clone(&self) -> Self {
        Self { raw: Arc::clone(&self.raw), exit: Arc::clone(&self.exit) }
    }
}

impl<A, E> fmt::Debug for SharedFiber<A, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SharedFiber").field(&self.raw).finish()
    }
}

/// Interrupts or observes a fiber without owning its result.
#[derive(Clone)]
pub struct InterruptHandle(Arc<RawFiber>);

impl InterruptHandle {
    /// The fiber's identifier.
    #[must_use]
    pub fn id(&self) -> FiberId {
        self.0.id()
    }

    /// Whether the fiber has finished.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.0.is_done()
    }

    /// Asks the fiber to stop, from outside any fiber, without waiting.
    pub fn interrupt_now(&self) {
        self.0.interrupt_fork(None);
    }

    /// Asks the fiber to stop on behalf of the running fiber, without waiting.
    pub fn interrupt_fork<E, R>(&self) -> Effect<(), E, R> {
        let fiber = Arc::clone(&self.0);
        Effect::from_raw_unchecked(RawEffect::with_fiber(move |current| {
            fiber.interrupt_fork(Some(current.id()));
            RawEffect::unit()
        }))
    }

    /// Interrupts the fiber on behalf of the running fiber and waits until it has finished,
    /// leaving its exit for whoever joins it.
    pub fn interrupt<E, R>(&self) -> Effect<(), E, R> {
        let fiber = Arc::clone(&self.0);
        Effect::from_raw_unchecked(RawEffect::with_fiber(move |current| {
            fiber.interrupt_fork(Some(current.id()));
            let waiting = Arc::clone(&fiber);
            RawEffect::async_with(move |_| {
                let waiting = Arc::clone(&waiting);
                AsyncStart::new(async move {
                    waiting.wait().await;
                    RawExit::unit()
                })
            })
        }))
    }

    /// Succeeds with what the fiber's exit was, without its values, once it has finished.
    pub fn poll<E, R>(&self) -> Effect<Option<Exit<(), ()>>, E, R> {
        let fiber = Arc::clone(&self.0);
        Effect::from_raw_unchecked(RawEffect::suspend(move || {
            succeed_once(fiber.poll().map(exit_from_raw::<(), ()>))
        }))
    }
}

impl fmt::Debug for InterruptHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("InterruptHandle").field(&self.0).finish()
    }
}

impl<A, E> Fiber<A, E> {
    /// Succeeds with what the fiber's exit was, without its values, once it has finished.
    pub fn poll<E2, R>(&self) -> Effect<Option<Exit<(), ()>>, E2, R> {
        self.interrupt_handle().poll()
    }

    /// Succeeds with whether the fiber has finished.
    pub fn is_done<E2, R>(&self) -> Effect<bool, E2, R> {
        let fiber = Arc::clone(&self.raw);
        Effect::from_raw_unchecked(RawEffect::suspend(move || succeed_once(fiber.is_done())))
    }

    /// Asks the fiber to stop on behalf of the running fiber, without waiting.
    pub fn interrupt_fork<E2, R>(&self) -> Effect<(), E2, R> {
        self.interrupt_handle().interrupt_fork()
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::SharedFiber;
    use crate::effect::Effect;
    use crate::requirements::NoRequirements;

    #[tokio::test]
    async fn a_fiber_converts_into_a_shared_fiber_every_caller_can_join() {
        let shared: SharedFiber<u8, Infallible> = Effect::<u8>::succeed(4).run_fork().into();
        let first = shared.join::<NoRequirements>().run().await;
        let second = shared.join::<NoRequirements>().run().await;
        assert_eq!((first.ok(), second.ok()), (Some(4), Some(4)));
    }
}
