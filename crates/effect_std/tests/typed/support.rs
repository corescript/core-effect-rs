use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use effect_std::Effect;
use tokio::sync::watch;

pub(crate) type Log = Arc<Mutex<Vec<&'static str>>>;

/// An effect that appends `entry` to `log`; usable with any failure type and environment.
pub(crate) fn record<E: Send + Sync + 'static, R: 'static>(
    log: &Log,
    entry: &'static str,
) -> Effect<(), E, R> {
    let log = Arc::clone(log);
    Effect::sync(move || log.lock().unwrap_or_else(PoisonError::into_inner).push(entry))
}

pub(crate) fn entries(log: &Log) -> Vec<&'static str> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// How long a test waits for something that must happen before deciding it never will.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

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
