use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Wake, Waker};

use crate::context::Context;
use crate::effect::{AsyncStart, Effect};
use crate::exit::Exit;
use crate::fiber::{CURRENT_FIBER, Fiber};
use crate::references;
use crate::run_loop::{Mode, RunLoop};
use crate::scope::Scope;
use crate::sync::{BoxFuture, CatchUnwind, lock};
use crate::value::Value;
use crate::worker::Tracker;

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
///     .with_interruptibility(ForkInterruptibility::Inherit);
/// assert!(options.start_immediately());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ForkOptions {
    start_immediately: bool,
    interruptibility: ForkInterruptibility,
}

impl ForkOptions {
    /// Effect's defaults: scheduled, not started immediately, and interruptible.
    #[must_use]
    pub const fn new() -> Self {
        Self { start_immediately: false, interruptibility: ForkInterruptibility::Interruptible }
    }

    /// Whether the child runs on the forking task until its first suspension, before the parent
    /// continues, instead of being scheduled.
    ///
    /// Every waker the child registers during that first run wakes it once its scheduler runs
    /// it, so a future that keeps the waker of its first poll is never lost.
    #[must_use]
    pub const fn with_start_immediately(mut self, start_immediately: bool) -> Self {
        self.start_immediately = start_immediately;
        self
    }

    /// The child's initial interruptibility.
    #[must_use]
    pub const fn with_interruptibility(mut self, interruptibility: ForkInterruptibility) -> Self {
        self.interruptibility = interruptibility;
        self
    }

    /// Whether the child starts immediately.
    #[must_use]
    pub const fn start_immediately(&self) -> bool {
        self.start_immediately
    }

    /// The child's initial interruptibility.
    #[must_use]
    pub const fn interruptibility(&self) -> ForkInterruptibility {
        self.interruptibility
    }

    fn child_interruptible(self, parent_interruptible: bool) -> bool {
        match self.interruptibility {
            ForkInterruptibility::Inherit => parent_interruptible,
            ForkInterruptibility::Interruptible => true,
            ForkInterruptibility::Uninterruptible => false,
        }
    }
}

/// Starts a fiber running `effect` with `context`, supervised by `parent` when given.
///
/// A fiber whose task cannot be started finishes at once with the scheduler's defect, so waiting
/// on it never hangs. A fiber started with a worker's context runs only when the worker admits
/// it, which tracks it until it finishes; one the worker refuses finishes at once with the
/// worker's defect, before reaching its scheduler.
pub(crate) fn spawn(
    effect: Effect,
    context: Context,
    parent: Option<&Arc<Fiber>>,
    interruptible: bool,
    start_immediately: bool,
) -> Arc<Fiber> {
    let scheduler = references::scheduler(&context);
    let worker = Tracker::of(&context);
    let fiber = Fiber::new(context, parent);
    if let Some(worker) = worker
        && let Err(refused) = worker.admit(&fiber)
    {
        fiber.complete(Exit::die(refused));
        return fiber;
    }
    if let Some(parent) = parent {
        parent.add_child(&fiber);
    }
    let mut task = fiber_task(Arc::clone(&fiber), effect, interruptible);
    if start_immediately {
        let mut started = StartedEarly::new(task);
        if started.poll_task().is_ready() {
            return fiber;
        }
        task = Box::pin(started);
    }
    if let Err(defect) = scheduler.spawn(task) {
        fiber.complete(Exit::die(defect));
    }
    fiber
}

fn fiber_task(fiber: Arc<Fiber>, effect: Effect, interruptible: bool) -> BoxFuture<()> {
    let run_loop = RunLoop::new(Arc::clone(&fiber), interruptible, Mode::Async);
    let running =
        CatchUnwind::new(Box::pin(CURRENT_FIBER.scope(Arc::clone(&fiber), run_loop.run(effect))));
    Box::pin(async move {
        let exit = running.await;
        fiber.complete(exit);
    })
}

/// A fiber task first polled on the forking task, before its scheduler has it.
///
/// The task sees one waker for its whole life. It forwards to the waker of whichever scheduler
/// task polls this one, so a waker the task kept from its first poll still wakes it later. A wake
/// before the scheduler's first poll needs no forwarding: a newly scheduled task is polled anyway.
struct StartedEarly {
    task: BoxFuture<()>,
    forward: Arc<Forward>,
    waker: Waker,
}

#[derive(Default)]
struct Forward {
    target: Mutex<Option<Waker>>,
}

impl Wake for Forward {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let target = lock(&self.target).clone();
        if let Some(target) = target {
            target.wake();
        }
    }
}

impl StartedEarly {
    fn new(task: BoxFuture<()>) -> Self {
        let forward = Arc::new(Forward::default());
        Self { task, waker: Waker::from(Arc::clone(&forward)), forward }
    }

    fn poll_task(&mut self) -> Poll<()> {
        self.task.as_mut().poll(&mut TaskContext::from_waker(&self.waker))
    }
}

impl Future for StartedEarly {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        {
            let mut target = lock(&self.forward.target);
            if !target.as_ref().is_some_and(|known| known.will_wake(cx.waker())) {
                *target = Some(cx.waker().clone());
            }
        }
        self.poll_task()
    }
}

/// Succeeds with `()` once `fiber` has finished, leaving its exit for a joiner.
pub(crate) fn await_done(fiber: Arc<Fiber>) -> Effect {
    Effect::async_with(move |_| {
        let fiber = Arc::clone(&fiber);
        AsyncStart::new(async move {
            fiber.wait().await;
            Exit::unit()
        })
    })
}

impl Effect {
    /// Starts `self` on a child fiber supervised by the running fiber, succeeding with the child
    /// (`Arc<Fiber>`). When the parent finishes it interrupts the child and waits for it.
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
            Self::once(Exit::Success(Value::owned(child)))
        })
    }

    /// Starts `self` on an unsupervised daemon fiber that outlives the running fiber, succeeding
    /// with the child (`Arc<Fiber>`).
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
            Self::once(Exit::Success(Value::owned(child)))
        })
    }

    /// Starts `self` on a fiber that lives as long as `scope`, succeeding with the child
    /// (`Arc<Fiber>`). Closing the scope interrupts the child and waits for it; a closed scope
    /// interrupts it at once.
    pub fn fork_in(self, scope: Scope, options: ForkOptions) -> Self {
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
            let stop = move |_: &Exit| {
                target.interrupt_fork(by);
                await_done(Arc::clone(&target))
            };
            match scope.add_finalizer_sync(stop) {
                Ok(key) => {
                    let scope = scope.clone();
                    child.on_done(Box::new(move || {
                        scope.remove_finalizer(key);
                    }));
                }
                Err(_) => child.interrupt_fork(by),
            }
            Self::once(Exit::Success(Value::owned(child)))
        })
    }

    /// Runs `self` on a detached fiber; interrupting the caller returns at once while `self` is
    /// interrupted, and finishes its finalizers, in the background.
    pub fn disconnect(self) -> Self {
        Self::async_with(move |current| {
            let by = Some(current.id());
            let child =
                spawn(self.clone(), current.context(), None, current.is_interruptible(), false);
            let waiting = Arc::clone(&child);
            let canceler = Self::from_fn(move || {
                child.interrupt_fork(by);
                Exit::unit()
            });
            AsyncStart::new(async move {
                waiting.wait().await;
                waiting.take_exit().unwrap_or_else(Exit::unit)
            })
            .on_interrupt(canceler)
        })
    }
}
