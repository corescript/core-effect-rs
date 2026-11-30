use std::any::Any;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_rt::{RawCause, RawContext, RawEffect, RawExit, RawFailure, RawFiber, RawValue};
use tokio::sync::{Barrier, watch};

pub(crate) type Log = Arc<Mutex<Vec<&'static str>>>;

pub(crate) fn record(log: &Log, entry: &'static str) -> RawEffect {
    let log = Arc::clone(log);
    RawEffect::from_fn(move || {
        log.lock().unwrap_or_else(PoisonError::into_inner).push(entry);
        RawExit::unit()
    })
}

pub(crate) fn entries(log: &Log) -> Vec<&'static str> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn succeed<T: Clone + Send + Sync + 'static>(value: T) -> RawEffect {
    RawEffect::from_fn(move || RawExit::Success(RawValue::owned(value.clone())))
}

pub(crate) fn fail<E: Clone + Send + Sync + 'static>(error: E) -> RawEffect {
    RawEffect::from_fn(move || RawExit::fail(RawFailure::new(error.clone())))
}

pub(crate) async fn run(effect: RawEffect) -> RawExit {
    effect_rt::run(effect, RawContext::empty()).await
}

pub(crate) fn success<T: Any>(exit: RawExit) -> T {
    match exit {
        RawExit::Success(value) => match value.take::<T>() {
            Ok(value) => value,
            Err(defect) => panic!("unexpected value: {defect}"),
        },
        RawExit::Failure(cause) => panic!("expected success, got {cause:?}"),
    }
}

pub(crate) fn failure(exit: RawExit) -> RawCause {
    match exit {
        RawExit::Success(value) => panic!("expected failure, got {value:?}"),
        RawExit::Failure(cause) => cause,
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
    pub(crate) fn opening(&self) -> RawEffect {
        let gate = self.clone();
        RawEffect::from_fn(move || {
            gate.open();
            RawExit::unit()
        })
    }

    /// An effect that waits, interruptibly, until the gate is open.
    pub(crate) fn wait(&self) -> RawEffect {
        let gate = Arc::clone(&self.0);
        RawEffect::from_future(move || {
            let mut opened = gate.subscribe();
            async move {
                drop(opened.wait_for(|open| *open).await);
                RawExit::unit()
            }
        })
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
pub(crate) async fn finished(fiber: &RawFiber) -> RawExit {
    let waited = tokio::time::timeout(PATIENCE, fiber.wait()).await;
    assert!(waited.is_ok(), "fiber {} never finished", fiber.id());
    fiber.take_exit().unwrap_or_else(|| panic!("fiber {} has no exit", fiber.id()))
}

/// An effect that waits until `parties` effects are waiting together, so sequential execution
/// never completes it.
pub(crate) fn rendezvous(barrier: &Arc<Barrier>) -> RawEffect {
    let barrier = Arc::clone(barrier);
    RawEffect::from_future(move || {
        let barrier = Arc::clone(&barrier);
        async move {
            barrier.wait().await;
            RawExit::unit()
        }
    })
}
