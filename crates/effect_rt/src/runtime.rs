use std::fmt;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Waker};

use crate::context::Context;
use crate::defect::{AsyncInRunSyncDefect, Defect};
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::{CURRENT_FIBER, Fiber};
use crate::fork::spawn;
use crate::run_loop::{Mode, RunLoop};
use crate::sync::{BoxFuture, catch};

/// Starts `effect` on a new root fiber with `context` and returns the fiber without waiting.
///
/// The fiber runs on the context's scheduler, by default the Tokio runtime running the caller.
/// When it cannot be started, for example outside a Tokio runtime, the returned fiber has already
/// finished with the scheduler's defect.
#[must_use]
pub fn run_fork(effect: Effect, context: Context) -> Arc<Fiber> {
    spawn(effect, context, None, true, false)
}

/// Runs `effect` on a new root fiber with `context`, completing with its exit.
///
/// The fiber starts when the returned future is first polled. Dropping the future before the
/// fiber finishes interrupts the fiber, which still runs its finalizers on its own task.
pub fn run(effect: Effect, context: Context) -> RunFuture {
    RunFuture { start: Some((effect, context)), awaiting: None }
}

/// Runs `effect` with `context` on the calling thread, without a Tokio runtime.
///
/// Any asynchronous operation (a future, a sleep, a yield to other fibers' completion) ends the
/// run with an [`AsyncInRunSyncDefect`] defect.
#[must_use]
pub fn run_sync(effect: Effect, context: Context) -> Exit {
    let fiber = Fiber::new(context, None);
    let run_loop = RunLoop::new(Arc::clone(&fiber), true, Mode::Sync);
    let mut running = pin!(CURRENT_FIBER.scope(Arc::clone(&fiber), run_loop.run(effect)));
    let mut cx = TaskContext::from_waker(Waker::noop());
    let exit = match catch(|| running.as_mut().poll(&mut cx)) {
        Ok(Poll::Ready(exit)) => exit,
        Ok(Poll::Pending) => Exit::die(Defect::with_payload(AsyncInRunSyncDefect)),
        Err(defect) => Exit::die(defect),
    };
    fiber.complete(exit.erased());
    exit
}

/// The future [`run`] returns: the exit of an effect running on its own root fiber.
#[must_use = "the effect does not start until the future is polled"]
pub struct RunFuture {
    start: Option<(Effect, Context)>,
    awaiting: Option<Awaiting>,
}

impl RunFuture {
    /// The fiber running the effect, once the future has been polled.
    #[must_use]
    pub fn fiber(&self) -> Option<&Arc<Fiber>> {
        self.awaiting.as_ref().map(|awaiting| &awaiting.fiber)
    }
}

impl Future for RunFuture {
    type Output = Exit;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Exit> {
        if let Some((effect, context)) = self.start.take() {
            self.awaiting = Some(Awaiting::new(run_fork(effect, context)));
        }
        match self.awaiting.as_mut() {
            Some(awaiting) => awaiting.poll_exit(cx),
            None => {
                Poll::Ready(Exit::die(Defect::new("a run future was polled after it completed")))
            }
        }
    }
}

impl fmt::Debug for RunFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunFuture").field("fiber", &self.fiber()).finish_non_exhaustive()
    }
}

/// Waits for a root fiber's exit; dropped before the fiber finishes, it interrupts the fiber,
/// which still runs its finalizers wherever it runs.
pub(crate) struct Awaiting {
    fiber: Arc<Fiber>,
    waiting: Option<BoxFuture<()>>,
}

impl Awaiting {
    pub(crate) fn new(fiber: Arc<Fiber>) -> Self {
        let waited = Arc::clone(&fiber);
        Self { fiber, waiting: Some(Box::pin(async move { waited.wait().await })) }
    }

    pub(crate) fn fiber(&self) -> &Arc<Fiber> {
        &self.fiber
    }

    pub(crate) fn poll_exit(&mut self, cx: &mut TaskContext<'_>) -> Poll<Exit> {
        let Some(waiting) = self.waiting.as_mut() else {
            return Poll::Ready(Exit::die(Defect::new(
                "a run future was polled after it completed",
            )));
        };
        if waiting.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        self.waiting = None;
        Poll::Ready(
            self.fiber.take_exit().unwrap_or_else(|| {
                Exit::die(Defect::new("the root fiber's exit was already taken"))
            }),
        )
    }
}

impl Drop for Awaiting {
    fn drop(&mut self) {
        if !self.fiber.is_done() {
            self.fiber.interrupt_fork(None);
        }
    }
}
