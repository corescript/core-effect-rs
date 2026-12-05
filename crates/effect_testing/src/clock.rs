use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, SystemTime};

use effect_rt::{BoxFuture, Clock};
use effect_std::{
    Context, Defect, Effect, Effectful, Layer, NoRequirements, Reference, references,
};
use tokio::sync::oneshot;

use crate::executor::{CurrentTestExecutor, TestExecutor};

#[derive(Debug)]
struct ClockState {
    now: SystemTime,
    next_sleeper: u64,
    sleepers: BTreeMap<(SystemTime, u64), oneshot::Sender<()>>,
}

/// A clock whose time moves only when a test moves it.
///
/// Sleeping on it registers a sleeper at a virtual deadline. [`TestClock::advance`] and
/// [`TestClock::set_time`] wake due sleepers one at a time in deadline order, letting every
/// fiber run until it parks before the next wake-up, so chained sleeps and schedules fire at
/// their exact virtual ticks. [`run_effect_test`](crate::run_effect_test) installs one starting at
/// the Unix epoch, as [`TestClock::default`] does; [`TestClock::layer`] installs another.
#[derive(Clone)]
pub struct TestClock {
    state: Arc<Mutex<ClockState>>,
}

impl TestClock {
    /// A clock reading `start`, with no sleepers.
    #[must_use]
    pub fn new(start: SystemTime) -> Self {
        let state = ClockState { now: start, next_sleeper: 0, sleepers: BTreeMap::new() };
        Self { state: Arc::new(Mutex::new(state)) }
    }

    /// A layer replacing the clock effects read and sleep on with a new test clock reading
    /// `start`.
    pub fn layer<E, In>(start: SystemTime) -> Layer<NoRequirements, E, In> {
        Layer::succeed_context(Self::new(start).installed_in(&Context::empty()))
    }

    /// `context` with this clock as the one effects read and sleep on.
    pub(crate) fn installed_in(
        &self,
        context: &Context<NoRequirements>,
    ) -> Context<NoRequirements> {
        context
            .with_reference::<references::Clock>(Arc::new(self.clone()))
            .with_reference::<CurrentTestClock>(Some(self.clone()))
    }

    /// The clock's current virtual time, as [`Clock::now`] reads it.
    #[must_use]
    pub fn now(&self) -> SystemTime {
        self.lock().now
    }

    /// How many fibers are asleep on the clock, waiting for virtual time to reach them.
    #[must_use]
    pub fn pending_sleepers(&self) -> usize {
        self.lock().sleepers.len()
    }

    /// Moves the running test's clock forward by `duration`, waking each sleeper due by then in
    /// deadline order and letting fibers run until they park after each.
    pub fn advance<E: Send + Sync + 'static, R: 'static>(duration: Duration) -> Effect<(), E, R> {
        Self::move_to(move |clock| clock.now() + duration)
    }

    /// Sets the running test's clock to `time`, waking each sleeper due by then as
    /// [`TestClock::advance`] does. Setting an earlier time wakes no one.
    pub fn set_time<E: Send + Sync + 'static, R: 'static>(time: SystemTime) -> Effect<(), E, R> {
        Self::move_to(move |_| time)
    }

    fn move_to<E: Send + Sync + 'static, R: 'static>(
        target: impl Fn(&Self) -> SystemTime + Send + Sync + 'static,
    ) -> Effect<(), E, R> {
        let target = Arc::new(target);
        let current =
            Effect::reference::<CurrentTestClock>().zip(Effect::reference::<CurrentTestExecutor>());
        current.flat_map(move |(clock, executor)| match clock {
            Some(clock) => {
                let target = Arc::clone(&target);
                Effect::from_future(move || {
                    let (clock, executor, target) =
                        (clock.clone(), executor.clone(), target(&clock));
                    async move { clock.run_until(target, executor.as_ref()).await }
                })
            }
            None => Effect::die(Defect::new("the TestClock moved outside the test runtime")),
        })
    }

    async fn run_until(&self, target: SystemTime, executor: Option<&TestExecutor>) {
        drain(executor).await;
        while let Some(sleeper) = self.pop_due(target) {
            // A sleeper dropped after it was popped has no one left to wake.
            let _ = sleeper.send(());
            drain(executor).await;
        }
        self.advance_to(target);
        drain(executor).await;
    }

    fn advance_to(&self, target: SystemTime) {
        self.lock().now = target;
    }

    fn pop_due(&self, target: SystemTime) -> Option<oneshot::Sender<()>> {
        let mut state = self.lock();
        let entry = state.sleepers.first_entry().filter(|entry| entry.key().0 <= target)?;
        let ((deadline, _), sleeper) = entry.remove_entry();
        state.now = state.now.max(deadline);
        Some(sleeper)
    }

    fn lock(&self) -> MutexGuard<'_, ClockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn drain(executor: Option<&TestExecutor>) {
    if let Some(executor) = executor {
        executor.drain_until_quiescent().await;
    }
}

impl Default for TestClock {
    /// A clock reading the Unix epoch, with no sleepers.
    fn default() -> Self {
        Self::new(SystemTime::UNIX_EPOCH)
    }
}

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        self.lock().now
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        if duration.is_zero() {
            return Box::pin(async {});
        }
        let (wake, woken) = oneshot::channel();
        let mut state = self.lock();
        let key = (state.now + duration, state.next_sleeper);
        state.next_sleeper += 1;
        state.sleepers.insert(key, wake);
        Box::pin(Sleep { clock: self.clone(), key, woken })
    }
}

/// A sleeper on a test clock: done once the clock wakes it, and gone from the clock once dropped,
/// so an interrupted sleep leaves nothing behind.
struct Sleep {
    clock: TestClock,
    key: (SystemTime, u64),
    woken: oneshot::Receiver<()>,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<()> {
        // The clock removes a sleeper only to wake it, so the sender is never dropped unsent.
        Pin::new(&mut self.woken).poll(cx).map(|_| ())
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.clock.lock().sleepers.remove(&self.key);
    }
}

impl fmt::Debug for TestClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.lock();
        f.debug_struct("TestClock")
            .field("now", &state.now)
            .field("sleepers", &state.sleepers.len())
            .finish()
    }
}

/// The test clock effects in the running test read, if any.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CurrentTestClock;

impl Reference for CurrentTestClock {
    type Value = Option<TestClock>;
    const ID: &'static str = "effect/testing/TestClock";

    fn default_value() -> Self::Value {
        None
    }
}
