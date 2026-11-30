use std::sync::{Arc, Mutex, PoisonError};

use effect_std::{Effect, Has, ScopedEffect, environment, service};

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

/// A scoped resource named `name` whose acquisition and release `log` records.
pub(crate) fn resource<E: Send + Sync + 'static, R: 'static>(
    log: &Log,
    name: &'static str,
) -> ScopedEffect<&'static str, E, R> {
    let release_log = Arc::clone(log);
    Effect::acquire_release(record(log, format!("acquire {name}")).as_value(name), move |_, _| {
        record(&release_log, format!("release {name}"))
    })
}

#[service("test/Store")]
pub(crate) struct Store {
    pub(crate) name: &'static str,
}

#[service("test/Logger")]
pub(crate) struct Logger {
    pub(crate) log: Log,
}

#[service("test/Analytics")]
pub(crate) struct Analytics {
    pub(crate) events: Log,
}

#[environment]
pub(crate) struct AppEnv(Store, Logger);

/// Reads the store's name and logs it, through two services.
pub(crate) fn describe<R: Has<Store> + Has<Logger>>() -> Effect<String, String, R> {
    effect_std::effect! {
        let store = effect_std::yield_!(Store);
        let logger = effect_std::yield_!(Logger);
        effect_std::yield_!(record(&logger.log, format!("described {}", store.name)));
        Ok(format!("store {}", store.name))
    }
}

/// Like [`describe`], and also records an analytics event.
pub(crate) fn checkout<R>() -> Effect<String, String, R>
where
    R: Has<Store> + Has<Logger> + Has<Analytics>,
{
    effect_std::effect! {
        let description = effect_std::yield_!(describe());
        let analytics = effect_std::yield_!(Analytics);
        effect_std::yield_!(record(&analytics.events, "checkout"));
        Ok(description)
    }
}
