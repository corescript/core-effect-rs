use std::fmt;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use crate::context::RawContext;
use crate::defect::{AsyncInRunSyncDefect, Defect};
use crate::effect::RawEffect;
use crate::exit::RawExit;
use crate::fiber::{CURRENT_FIBER, RawFiber};
use crate::fork::spawn;
use crate::run_loop::{Mode, RunLoop};
use crate::sync::{BoxFuture, catch};

/// Starts `effect` on a new root fiber with `context` and returns the fiber without waiting.
///
/// The fiber runs on the context's scheduler, by default the Tokio runtime running the caller.
/// When it cannot be started, for example outside a Tokio runtime, the returned fiber has already
/// finished with the scheduler's defect.
#[must_use]
pub fn run_fork(effect: RawEffect, context: RawContext) -> Arc<RawFiber> {
    spawn(effect, context, None, true, false)
}

/// Runs `effect` on a new root fiber with `context`, completing with its exit.
///
/// The fiber starts when the returned future is first polled. Dropping the future before the
/// fiber finishes interrupts the fiber, which still runs its finalizers on its own task.
pub fn run(effect: RawEffect, context: RawContext) -> RunFuture {
    RunFuture { start: Some((effect, context)), fiber: None, waiting: None }
}

/// Runs `effect` with `context` on the calling thread, without a Tokio runtime.
///
/// Any asynchronous operation (a future, a sleep, a yield to other fibers' completion) ends the
/// run with an [`AsyncInRunSyncDefect`] defect.
#[must_use]
pub fn run_sync(effect: RawEffect, context: RawContext) -> RawExit {
    let fiber = RawFiber::new(context, None);
    let run_loop = RunLoop::new(Arc::clone(&fiber), true, Mode::Sync);
    let mut running = pin!(CURRENT_FIBER.scope(Arc::clone(&fiber), run_loop.run(effect)));
    let mut cx = Context::from_waker(Waker::noop());
    let exit = match catch(|| running.as_mut().poll(&mut cx)) {
        Ok(Poll::Ready(exit)) => exit,
        Ok(Poll::Pending) => RawExit::die(Defect::with_payload(AsyncInRunSyncDefect)),
        Err(defect) => RawExit::die(defect),
    };
    fiber.complete(exit.erased());
    exit
}

/// The future [`run`] returns: the exit of an effect running on its own root fiber.
#[must_use = "the effect does not start until the future is polled"]
pub struct RunFuture {
    start: Option<(RawEffect, RawContext)>,
    fiber: Option<Arc<RawFiber>>,
    waiting: Option<BoxFuture<()>>,
}

impl RunFuture {
    /// The fiber running the effect, once the future has been polled.
    #[must_use]
    pub fn fiber(&self) -> Option<&Arc<RawFiber>> {
        self.fiber.as_ref()
    }
}

impl Future for RunFuture {
    type Output = RawExit;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<RawExit> {
        if let Some((effect, context)) = self.start.take() {
            let fiber = run_fork(effect, context);
            let waiting = Arc::clone(&fiber);
            self.waiting = Some(Box::pin(async move { waiting.wait().await }));
            self.fiber = Some(fiber);
        }
        let Some(waiting) = self.waiting.as_mut() else {
            return Poll::Ready(RawExit::die(Defect::new(
                "a run future was polled after it completed",
            )));
        };
        if waiting.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        self.waiting = None;
        let exit = self.fiber.as_ref().and_then(|fiber| fiber.take_exit());
        Poll::Ready(exit.unwrap_or_else(|| {
            RawExit::die(Defect::new("the root fiber's exit was already taken"))
        }))
    }
}

impl Drop for RunFuture {
    fn drop(&mut self) {
        if let Some(fiber) = &self.fiber
            && !fiber.is_done()
        {
            fiber.interrupt_fork(None);
        }
    }
}

impl fmt::Debug for RunFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunFuture").field("fiber", &self.fiber).finish_non_exhaustive()
    }
}
