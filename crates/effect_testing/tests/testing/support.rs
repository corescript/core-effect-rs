use std::sync::{Arc, Mutex, PoisonError};

use effect_std::Effect;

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
