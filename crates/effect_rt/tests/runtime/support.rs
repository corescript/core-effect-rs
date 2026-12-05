use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_rt::{Cause, Context, Effect, Exit, Failure, Fiber, Value};
use tokio::sync::{Barrier, watch};

pub(crate) type Log = Arc<Mutex<Vec<&'static str>>>;

pub(crate) fn record(log: &Log, entry: &'static str) -> Effect {
    let log = Arc::clone(log);
    Effect::from_fn(move || {
        log.lock().unwrap_or_else(PoisonError::into_inner).push(entry);
        Exit::unit()
    })
}

pub(crate) fn entries(log: &Log) -> Vec<&'static str> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn succeed<T: Clone + Send + Sync + 'static>(value: T) -> Effect {
    Effect::from_fn(move || Exit::Success(Value::owned(value.clone())))
}

pub(crate) fn fail<E: Clone + Send + Sync + 'static>(error: E) -> Effect {
    Effect::from_fn(move || Exit::fail(Failure::new(error.clone())))
}

pub(crate) async fn run(effect: Effect) -> Exit {
    effect_rt::run(effect, Context::empty()).await
}

pub(crate) fn success<T: Any>(exit: Exit) -> T {
    match exit {
        Exit::Success(value) => match value.take::<T>() {
            Ok(value) => value,
            Err(defect) => panic!("unexpected value: {defect}"),
        },
        Exit::Failure(cause) => panic!("expected success, got {cause:?}"),
    }
}

pub(crate) fn failure(exit: Exit) -> Cause {
    match exit {
        Exit::Success(value) => panic!("expected failure, got {value:?}"),
        Exit::Failure(cause) => cause,
    }
}

/// A one-way switch tests use to order fibers deterministically instead of sleeping.
#[derive(Clone)]
pub(crate) struct Gate(Arc<watch::Sender<bool>>);

impl Gate {
    pub(crate) fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    pub(crate) fn open(&self) {
        self.0.send_replace(true);
    }

    /// An effect that opens the gate.
    pub(crate) fn opening(&self) -> Effect {
        let gate = self.clone();
        Effect::from_fn(move || {
            gate.open();
            Exit::unit()
        })
    }

    /// An effect that waits, interruptibly, until the gate is open.
    pub(crate) fn wait(&self) -> Effect {
        let gate = Arc::clone(&self.0);
        Effect::from_future(move || {
            let mut opened = gate.subscribe();
            async move {
                drop(opened.wait_for(|open| *open).await);
                Exit::unit()
            }
        })
    }

    /// Waits until the gate is open, however long that takes.
    pub(crate) async fn until_open(&self) {
        let mut opened = self.0.subscribe();
        drop(opened.wait_for(|open| *open).await);
    }

    /// Waits until the gate is open, failing the test after a generous timeout.
    pub(crate) async fn opened(&self) {
        let mut opened = self.0.subscribe();
        let waited = tokio::time::timeout(PATIENCE, opened.wait_for(|open| *open)).await;
        assert!(waited.is_ok(), "the gate never opened");
    }
}

/// How long a test waits for something that must happen before deciding it never will.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// Waits for `fiber` to finish, failing the test after [`PATIENCE`], and takes its exit.
pub(crate) async fn finished(fiber: &Fiber) -> Exit {
    let waited = tokio::time::timeout(PATIENCE, fiber.wait()).await;
    assert!(waited.is_ok(), "fiber {} never finished", fiber.id());
    fiber.take_exit().unwrap_or_else(|| panic!("fiber {} has no exit", fiber.id()))
}

/// An effect that waits until `parties` effects are waiting together, so sequential execution
/// never completes it.
pub(crate) fn rendezvous(barrier: &Arc<Barrier>) -> Effect {
    let barrier = Arc::clone(barrier);
    Effect::from_future(move || {
        let barrier = Arc::clone(&barrier);
        async move {
            barrier.wait().await;
            Exit::unit()
        }
    })
}
