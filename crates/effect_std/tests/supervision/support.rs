use std::sync::{Arc, Mutex, PoisonError};

use effect_std::{Effect, Effectful};
use tokio::sync::watch;

pub(crate) type Log = Arc<Mutex<Vec<String>>>;

/// An effect that appends `entry` to `log`; usable with any failure type and environment.
pub(crate) fn record<E: Send + Sync + 'static, R: 'static>(
    log: &Log,
    entry: impl Into<String>,
) -> Effect<(), E, R> {
    let (log, entry) = (Arc::clone(log), entry.into());
    Effect::sync(move || log.lock().unwrap_or_else(PoisonError::into_inner).push(entry.clone()))
}

pub(crate) fn entries(log: &Log) -> Vec<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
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
}

pub(crate) type Plain<A, E = std::convert::Infallible> = Effect<A, E, effect_std::NoRequirements>;

/// An effect that opens `started`, then runs until interrupted, recording `"<name> interrupted"`.
pub(crate) fn until_interrupted<A: Send + 'static, E: Send + Sync + 'static>(
    log: &Log,
    name: &str,
    started: &Gate,
) -> Plain<A, E> {
    started.opening().zip_right(Effect::never()).on_interrupt({
        let (log, entry) = (Arc::clone(log), format!("{name} interrupted"));
        move |_| record(&log, entry.clone())
    })
}
