use std::convert::Infallible;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_std::runtime::AsyncInRunSyncDefect;
use effect_std::{Effect, Effectful, Fiber, NoRequirements, RunError};
use tokio::sync::watch;

pub(crate) type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

pub(crate) type Log<T = &'static str> = Arc<Mutex<Vec<T>>>;

/// An effect that appends `entry` to `log`; usable with any failure type and environment.
pub(crate) fn record<T, E, R>(log: &Log<T>, entry: T) -> Effect<(), E, R>
where
    T: Clone + Send + Sync + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    let log = Arc::clone(log);
    Effect::sync(move || lock(&log).push(entry.clone()))
}

pub(crate) fn entries<T: Clone>(log: &Log<T>) -> Vec<T> {
    lock(log).clone()
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a test waits for something that must happen before deciding it never will.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// Whether `effect` would have to suspend its fiber: run synchronously, it dies with
/// [`AsyncInRunSyncDefect`] instead of completing.
pub(crate) fn suspends<A, E>(effect: Plain<A, E>) -> bool
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    match effect.run_sync() {
        Err(RunError::Defect(cause)) => {
            cause.defects().any(|defect| defect.payload::<AsyncInRunSyncDefect>().is_some())
        }
        _ => false,
    }
}

/// Runs `effect` synchronously and returns its value, failing the test otherwise.
pub(crate) fn now<A, E>(effect: Plain<A, E>) -> A
where
    A: Send + 'static,
    E: Send + Sync + Debug + 'static,
{
    match effect.run_sync() {
        Ok(value) => value,
        Err(error) => panic!("expected an immediate success, got {error}"),
    }
}

/// Joins `fiber`, failing the test after [`PATIENCE`].
pub(crate) async fn joined<A, E>(fiber: Fiber<A, E>) -> Result<A, RunError<E>>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    let joined = tokio::time::timeout(PATIENCE, fiber.join::<NoRequirements>().run()).await;
    joined.unwrap_or_else(|_| panic!("the fiber never finished"))
}

/// Interrupts `fiber` from outside and joins it.
pub(crate) async fn interrupted<A, E>(fiber: Fiber<A, E>) -> Result<A, RunError<E>>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    fiber.interrupt_handle().interrupt_now();
    joined(fiber).await
}

/// A one-way switch tests use to order fibers deterministically instead of sleeping.
///
/// On the current-thread runtime `#[tokio::test]` uses, a fiber that opens a gate and then
/// starts a wait has suspended in that wait by the time the test observes the gate open.
#[derive(Clone)]
pub(crate) struct Gate(Arc<watch::Sender<bool>>);

impl Gate {
    pub(crate) fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    pub(crate) fn open(&self) {
        self.0.send_replace(true);
    }

    pub(crate) fn opening<E: Send + Sync + 'static, R: 'static>(&self) -> Effect<(), E, R> {
        let gate = self.clone();
        Effect::sync(move || gate.open())
    }

    pub(crate) fn wait<E: Send + Sync + 'static, R: 'static>(&self) -> Effect<(), E, R> {
        let gate = Arc::clone(&self.0);
        Effect::from_future(move || {
            let mut opened = gate.subscribe();
            async move {
                drop(opened.wait_for(|open| *open).await);
            }
        })
    }

    pub(crate) async fn opened(&self) {
        let mut opened = self.0.subscribe();
        let waited = tokio::time::timeout(PATIENCE, opened.wait_for(|open| *open)).await;
        assert!(waited.is_ok(), "the gate never opened");
    }
}

/// A fiber that opens a gate, then runs `effect`; returns once the fiber has suspended in it.
pub(crate) async fn suspended<A, E>(effect: Plain<A, E>) -> Fiber<A, E>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    let entered = Gate::new();
    let fiber = entered.opening().zip_right(effect).run_fork();
    entered.opened().await;
    fiber
}

/// Subscribes in a scope the test never closes, so the subscription lasts until unsubscribed.
pub(crate) fn subscribe<A: Clone + Send + Sync + 'static>(
    pubsub: &effect_std::PubSub<A>,
) -> effect_std::Subscription<A> {
    let strategy = effect_std::ExecutionStrategy::Sequential;
    let scope = now(effect_std::CloseableScope::make::<(), _>(strategy));
    now(pubsub.subscribe::<(), _>().provide_scope(scope.scope()))
}
