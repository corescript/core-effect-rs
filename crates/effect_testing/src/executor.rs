use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use effect_rt::{BoxFuture, Defect, Scheduler};
use effect_std::{Effect, Reference};
use tokio::runtime::Handle;

use crate::activity::{Activity, Tracked};

/// How many scheduler rounds a drain waits for fibers to park before giving up.
const MAX_DRAIN_ROUNDS: usize = 100_000;

/// The scheduler of the test runtime: runs fibers as tasks on the current Tokio runtime and
/// knows when every one of them has finished or parked.
///
/// A fiber is parked when it waits for something outside the runtime's control — a
/// [`TestClock`](crate::TestClock) sleeper, a `Deferred`, a queue, a semaphore — and active from
/// the moment it starts or is woken until it parks again. [`run_effect_test`](crate::run_effect_test)
/// installs one; [`TestClock`](crate::TestClock) drains it between virtual-time ticks.
#[derive(Clone, Default)]
pub struct TestExecutor {
    activity: Arc<Activity>,
}

impl TestExecutor {
    /// An executor with no fibers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many fibers are running or woken and waiting to run.
    #[must_use]
    pub fn active_fibers(&self) -> usize {
        self.activity.active()
    }

    /// Lets the runtime run until every fiber started on this executor, other than the calling
    /// fiber, has finished or parked.
    ///
    /// # Panics
    ///
    /// Panics when fibers keep running after many scheduler rounds, such as a fiber that yields
    /// in an endless loop; inside an effect the panic becomes a defect.
    pub async fn drain_until_quiescent(&self) {
        let own = usize::from(effect_rt::current_fiber_id().is_some());
        for _ in 0..MAX_DRAIN_ROUNDS {
            if self.activity.active() <= own {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the test runtime never became quiescent: a fiber keeps running without parking");
    }

    /// Lets the test runtime run until every other fiber has finished or parked.
    #[must_use]
    pub fn drain<E: Send + Sync + 'static, R: 'static>() -> Effect<(), E, R> {
        Effect::reference::<CurrentTestExecutor>().flat_map(|executor| match executor {
            Some(executor) => Effect::from_future(move || {
                let executor = executor.clone();
                async move { executor.drain_until_quiescent().await }
            }),
            None => Effect::die(Defect::new("TestExecutor::drain ran outside the test runtime")),
        })
    }
}

impl Scheduler for TestExecutor {
    fn spawn(&self, task: BoxFuture<()>) -> Result<(), Defect> {
        let runtime = Handle::try_current()
            .map_err(|_| Defect::new("the test runtime needs a Tokio runtime"))?;
        drop(runtime.spawn(Tracked::new(task, &self.activity)));
        Ok(())
    }

    fn yield_now(&self) -> BoxFuture<()> {
        Box::pin(Yield { yielded: false })
    }
}

/// Yields to other tasks once, waking itself at once rather than after the scheduler's tick as
/// Tokio's `yield_now` does, so a yielding fiber never looks parked.
struct Yield {
    yielded: bool,
}

impl Future for Yield {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            return Poll::Ready(());
        }
        self.yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

impl fmt::Debug for TestExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestExecutor").field("active_fibers", &self.active_fibers()).finish()
    }
}

/// The executor of the running test, if any.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CurrentTestExecutor;

impl Reference for CurrentTestExecutor {
    type Value = Option<TestExecutor>;
    const ID: &'static str = "effect/testing/TestExecutor";

    fn default_value() -> Self::Value {
        None
    }
}
