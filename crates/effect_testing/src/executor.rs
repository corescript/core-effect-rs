use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use effect_rt::{BoxFuture, Defect, FifoDriver, FifoScheduler, Scheduler};
use effect_std::{Context, Effect, Effectful, Layer, NoRequirements, Reference, references};
use tokio::runtime::Handle;

/// How many turns a drain waits for fibers to park before giving up.
const MAX_DRAIN_TURNS: u64 = 100_000;

/// The scheduler of the test runtime: runs fibers one turn at a time, strictly in the order they
/// become ready, and knows when every one of them has finished or parked.
///
/// It is a [`FifoScheduler`]: a fiber that starts, is woken, or yields goes behind every fiber
/// ready before it, so fibers take their turns in the same order on every run. A fiber is parked
/// when it waits for something outside the runtime's control — a [`TestClock`](crate::TestClock)
/// sleeper, a `Deferred`, a queue, a semaphore — and active from the moment it starts or is
/// woken until it parks again.
///
/// Its driver starts on the Tokio runtime that starts its first fiber.
/// [`run_effect_test`](crate::run_effect_test) installs one; [`TestExecutor::layer`] installs
/// another; [`TestClock`](crate::TestClock) drains it between virtual-time ticks.
#[derive(Clone)]
pub struct TestExecutor {
    scheduler: FifoScheduler,
    /// The driver, until the first fiber starts it.
    driver: Arc<Mutex<Option<FifoDriver>>>,
}

impl TestExecutor {
    /// An executor with no fibers.
    #[must_use]
    pub fn new() -> Self {
        let (scheduler, driver) = FifoScheduler::new();
        Self { scheduler, driver: Arc::new(Mutex::new(Some(driver))) }
    }

    /// A layer running the fibers forked under it on a new test executor, which
    /// [`TestExecutor::drain`] and [`TestClock`](crate::TestClock) drain.
    pub fn layer<E, In>() -> Layer<NoRequirements, E, In> {
        Layer::succeed_context(Self::new().installed_in(&Context::empty()))
    }

    /// `context` with this executor as the scheduler fibers fork onto.
    pub(crate) fn installed_in(
        &self,
        context: &Context<NoRequirements>,
    ) -> Context<NoRequirements> {
        context
            .with_reference::<references::Scheduler>(Arc::new(self.clone()))
            .with_reference::<CurrentTestExecutor>(Some(self.clone()))
    }

    /// How many fibers are running or woken and waiting to run.
    #[must_use]
    pub fn active_fibers(&self) -> usize {
        self.scheduler.active_tasks()
    }

    /// Lets the runtime run until every fiber started on this executor, other than the calling
    /// fiber, has finished or parked.
    ///
    /// # Panics
    ///
    /// Panics when fibers keep running for many turns without all parking, such as a fiber that
    /// yields in an endless loop; inside an effect the panic becomes a defect.
    pub async fn drain_until_quiescent(&self) {
        if let Err(busy) = self.scheduler.until_idle(MAX_DRAIN_TURNS).await {
            panic!("the test runtime never became quiescent: {busy}");
        }
    }

    /// Lets the test runtime run until every other fiber has finished or parked.
    pub fn drain<E: Send + Sync + 'static, R: 'static>() -> Effect<(), E, R> {
        Effect::reference::<CurrentTestExecutor>().flat_map(|executor| match executor {
            Some(executor) => Effect::from_future(move || {
                let executor = executor.clone();
                async move { executor.drain_until_quiescent().await }
            }),
            None => Effect::die(Defect::new("TestExecutor::drain ran outside the test runtime")),
        })
    }

    /// Starts the driver on the current Tokio runtime, unless it has started.
    fn start(&self) -> Result<(), Defect> {
        let mut pending = self.driver.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(driver) = pending.take() else {
            return Ok(());
        };
        match Handle::try_current() {
            Ok(runtime) => {
                drop(runtime.spawn(driver.drive()));
                Ok(())
            }
            Err(_) => {
                *pending = Some(driver);
                Err(Defect::new("the test executor needs a Tokio runtime"))
            }
        }
    }
}

impl Default for TestExecutor {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler for TestExecutor {
    fn spawn(&self, task: BoxFuture<()>) -> Result<(), Defect> {
        self.start()?;
        self.scheduler.spawn(task)
    }

    fn yield_now(&self) -> BoxFuture<()> {
        self.scheduler.yield_now()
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
