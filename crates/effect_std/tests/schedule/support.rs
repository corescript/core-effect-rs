use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use effect_std::runtime::{BoxFuture, Clock, Random};
use effect_std::{Context, Effectful, Schedule, ScheduleDecision, references};
use tokio::sync::watch;

/// How long a test waits for something that must happen before deciding it never will.
const PATIENCE: Duration = Duration::from_secs(5);

/// 2023-11-14T22:13:20Z, where test clocks start.
pub(crate) fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

pub(crate) fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

pub(crate) fn millis(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// A clock whose sleeps complete at once, advancing its time by the slept duration.
pub(crate) struct ManualClock {
    state: Mutex<ClockState>,
}

struct ClockState {
    now: SystemTime,
    sleeps: Vec<Duration>,
}

impl ManualClock {
    pub(crate) fn starting_at(now: SystemTime) -> Arc<Self> {
        Arc::new(Self { state: Mutex::new(ClockState { now, sleeps: Vec::new() }) })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ClockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every duration slept so far, in order.
    pub(crate) fn sleeps(&self) -> Vec<Duration> {
        self.state().sleeps.clone()
    }

    /// The time since [`start`].
    pub(crate) fn elapsed(&self) -> Duration {
        self.state().now.duration_since(start()).unwrap_or_default()
    }

    /// Moves time forward without sleeping, as work taking `duration` would.
    pub(crate) fn work(&self, duration: Duration) {
        self.state().now += duration;
    }

    /// A context whose clock is this one.
    pub(crate) fn context(self: &Arc<Self>) -> Context {
        Context::empty().with_reference::<references::Clock>(Arc::clone(self) as Arc<dyn Clock>)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        self.state().now
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        let mut state = self.state();
        state.now += duration;
        state.sleeps.push(duration);
        Box::pin(async {})
    }
}

/// A generator returning `draws` in turn, from the start again after the last.
pub(crate) struct Draws {
    draws: Vec<u64>,
    next: AtomicUsize,
}

impl Draws {
    pub(crate) fn of(draws: &[u64]) -> Arc<Self> {
        Arc::new(Self { draws: draws.to_vec(), next: AtomicUsize::new(0) })
    }
}

impl Random for Draws {
    fn next_u64(&self) -> u64 {
        let index = self.next.fetch_add(1, Ordering::SeqCst) % self.draws.len();
        self.draws[index]
    }
}

/// A generator whose floats are always `value`.
pub(crate) struct Float(pub(crate) f64);

impl Random for Float {
    fn next_u64(&self) -> u64 {
        0
    }

    fn next_f64(&self) -> f64 {
        self.0
    }
}

/// A deterministic `SplitMix64` generator, independent of the runtime's.
pub(crate) struct Seeded(Mutex<u64>);

impl Seeded {
    pub(crate) fn new(seed: u64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(seed)))
    }
}

impl Random for Seeded {
    fn next_u64(&self) -> u64 {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// A clock whose sleeps never complete; it reports when the first one starts.
pub(crate) struct StuckClock {
    asleep: watch::Sender<bool>,
}

impl StuckClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self { asleep: watch::channel(false).0 })
    }

    /// Waits until a fiber sleeps on this clock.
    pub(crate) async fn asleep(&self) {
        let mut asleep = self.asleep.subscribe();
        let waited = tokio::time::timeout(PATIENCE, asleep.wait_for(|asleep| *asleep)).await;
        assert!(waited.is_ok(), "nothing slept on the clock");
    }

    /// A context whose clock is this one.
    pub(crate) fn context(self: &Arc<Self>) -> Context {
        Context::empty().with_reference::<references::Clock>(Arc::clone(self) as Arc<dyn Clock>)
    }
}

impl Clock for StuckClock {
    fn now(&self) -> SystemTime {
        start()
    }

    fn sleep(&self, _: Duration) -> BoxFuture<()> {
        self.asleep.send_replace(true);
        Box::pin(std::future::pending())
    }
}

/// A context whose random generator is `random`.
pub(crate) fn with_random(random: Arc<dyn Random>) -> Context {
    Context::empty().with_reference::<references::Random>(random)
}

/// Feeds each input to one fresh run of `schedule` at `start() + offset`, collecting its
/// decisions, with `context` provided.
pub(crate) fn decisions_in<Out: Send + 'static, In: 'static>(
    schedule: &Schedule<Out, In>,
    steps: Vec<(Duration, In)>,
    context: &Context,
) -> Vec<ScheduleDecision<Out>> {
    let step = schedule.to_step().run_sync().expect("starting a schedule cannot fail");
    steps
        .into_iter()
        .map(|(offset, input)| {
            let decision = step.decide(start() + offset, &input).provide_context(context.clone());
            decision.run_sync().expect("a pure schedule step cannot fail")
        })
        .collect()
}

/// [`decisions_in`] with an empty context.
pub(crate) fn decisions<Out: Send + 'static, In: 'static>(
    schedule: &Schedule<Out, In>,
    steps: Vec<(Duration, In)>,
) -> Vec<ScheduleDecision<Out>> {
    decisions_in(schedule, steps, &Context::empty())
}

/// `count` unit inputs, all at the start time.
pub(crate) fn units(count: usize) -> Vec<(Duration, ())> {
    vec![(Duration::ZERO, ()); count]
}
