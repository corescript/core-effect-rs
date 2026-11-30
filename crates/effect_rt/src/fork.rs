use std::sync::Arc;
use std::task::{Context, Waker};

use crate::context::RawContext;
use crate::effect::{AsyncStart, RawEffect};
use crate::exit::RawExit;
use crate::fiber::{CURRENT_FIBER, RawFiber};
use crate::references;
use crate::run_loop::{Mode, RunLoop};
use crate::scope::RawScope;
use crate::sync::{BoxFuture, CatchUnwind};
use crate::value::RawValue;

/// Whether a forked fiber starts in an interruptible region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ForkInterruptibility {
    /// The same as the forking fiber's current region.
    Inherit,
    /// Interruptible, as Effect forks by default.
    #[default]
    Interruptible,
    /// Uninterruptible.
    Uninterruptible,
}

/// How to fork a fiber, following Effect 4's fork options.
///
/// ```
/// use effect_rt::{ForkInterruptibility, ForkOptions};
///
/// let options = ForkOptions::new()
///     .with_start_immediately(true)
///     .with_uninterruptible(ForkInterruptibility::Inherit);
/// assert!(options.start_immediately());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ForkOptions {
    start_immediately: bool,
    uninterruptible: ForkInterruptibility,
}

impl ForkOptions {
    /// Effect's defaults: scheduled, not started immediately, and interruptible.
    #[must_use]
    pub const fn new() -> Self {
        Self { start_immediately: false, uninterruptible: ForkInterruptibility::Interruptible }
    }

    /// Whether the child runs on the forking task until its first suspension, before the parent
    /// continues, instead of being scheduled.
    #[must_use]
    pub const fn with_start_immediately(mut self, start_immediately: bool) -> Self {
        self.start_immediately = start_immediately;
        self
    }

    /// The child's initial interruptibility.
    #[must_use]
    pub const fn with_uninterruptible(mut self, uninterruptible: ForkInterruptibility) -> Self {
        self.uninterruptible = uninterruptible;
        self
    }

    /// Whether the child starts immediately.
    #[must_use]
    pub const fn start_immediately(&self) -> bool {
        self.start_immediately
    }

    /// The child's initial interruptibility.
    #[must_use]
    pub const fn uninterruptible(&self) -> ForkInterruptibility {
        self.uninterruptible
    }

    fn child_interruptible(self, parent_interruptible: bool) -> bool {
        match self.uninterruptible {
            ForkInterruptibility::Inherit => parent_interruptible,
            ForkInterruptibility::Interruptible => true,
            ForkInterruptibility::Uninterruptible => false,
        }
    }
}

/// Starts a fiber running `effect` with `context`, supervised by `parent` when given.
///
/// A fiber whose task cannot be started finishes at once with the scheduler's defect, so waiting
/// on it never hangs.
pub(crate) fn spawn(
    effect: RawEffect,
    context: RawContext,
    parent: Option<&Arc<RawFiber>>,
    interruptible: bool,
    start_immediately: bool,
) -> Arc<RawFiber> {
    let scheduler = references::scheduler(&context);
    let fiber = RawFiber::new(context, parent);
    if let Some(parent) = parent {
        parent.add_child(&fiber);
    }
    let mut task = fiber_task(Arc::clone(&fiber), effect, interruptible);
    if start_immediately && task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready() {
        return fiber;
    }
    if let Err(defect) = scheduler.spawn(task) {
        fiber.complete(RawExit::die(defect));
    }
    fiber
}

fn fiber_task(fiber: Arc<RawFiber>, effect: RawEffect, interruptible: bool) -> BoxFuture<()> {
    let run_loop = RunLoop::new(Arc::clone(&fiber), interruptible, Mode::Async);
    let running =
        CatchUnwind::new(Box::pin(CURRENT_FIBER.scope(Arc::clone(&fiber), run_loop.run(effect))));
    Box::pin(async move {
        let exit = running.await;
        fiber.complete(exit);
    })
}

/// Succeeds with `()` once `fiber` has finished, leaving its exit for a joiner.
pub(crate) fn await_done(fiber: Arc<RawFiber>) -> RawEffect {
    RawEffect::async_with(move |_| {
        let fiber = Arc::clone(&fiber);
        AsyncStart::new(async move {
            fiber.wait().await;
            RawExit::unit()
        })
    })
}

impl RawEffect {
    /// Starts `self` on a child fiber supervised by the running fiber, succeeding with the child
    /// (`Arc<RawFiber>`). When the parent finishes it interrupts the child and waits for it.
    #[must_use]
    pub fn fork(self, options: ForkOptions) -> Self {
        Self::with_fiber(move |current| {
            let interruptible = options.child_interruptible(current.is_interruptible());
            let child = spawn(
                self.clone(),
                current.context(),
                Some(current.fiber()),
                interruptible,
                options.start_immediately,
            );
            Self::once(RawExit::Success(RawValue::owned(child)))
        })
    }

    /// Starts `self` on an unsupervised daemon fiber that outlives the running fiber, succeeding
    /// with the child (`Arc<RawFiber>`).
    #[must_use]
    pub fn fork_daemon(self, options: ForkOptions) -> Self {
        Self::with_fiber(move |current| {
            let interruptible = options.child_interruptible(current.is_interruptible());
            let child = spawn(
                self.clone(),
                current.context(),
                None,
                interruptible,
                options.start_immediately,
            );
            Self::once(RawExit::Success(RawValue::owned(child)))
        })
    }

    /// Starts `self` on a fiber that lives as long as `scope`, succeeding with the child
    /// (`Arc<RawFiber>`). Closing the scope interrupts the child and waits for it; a closed scope
    /// interrupts it at once.
    #[must_use]
    pub fn fork_in(self, scope: RawScope, options: ForkOptions) -> Self {
        Self::with_fiber(move |current| {
            let interruptible = options.child_interruptible(current.is_interruptible());
            let child = spawn(
                self.clone(),
                current.context(),
                None,
                interruptible,
                options.start_immediately,
            );
            let by = Some(current.id());
            let target = Arc::clone(&child);
            let stop = Arc::new(move |_: &RawExit| {
                target.interrupt_fork(by);
                await_done(Arc::clone(&target))
            });
            match scope.add_finalizer_now(stop) {
                Ok(key) => {
                    let scope = scope.clone();
                    child.on_done(Box::new(move || {
                        scope.remove_finalizer(key);
                    }));
                }
                Err(_) => child.interrupt_fork(by),
            }
            Self::once(RawExit::Success(RawValue::owned(child)))
        })
    }

    /// Runs `self` on a detached fiber; interrupting the caller returns at once while `self` is
    /// interrupted, and finishes its finalizers, in the background.
    #[must_use]
    pub fn disconnect(self) -> Self {
        Self::async_with(move |current| {
            let by = Some(current.id());
            let child =
                spawn(self.clone(), current.context(), None, current.is_interruptible(), false);
            let waiting = Arc::clone(&child);
            let canceler = Self::from_fn(move || {
                child.interrupt_fork(by);
                RawExit::unit()
            });
            AsyncStart::new(async move {
                waiting.wait().await;
                waiting.take_exit().unwrap_or_else(RawExit::unit)
            })
            .on_interrupt(canceler)
        })
    }
}
