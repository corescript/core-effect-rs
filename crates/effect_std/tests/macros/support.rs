use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use effect_std::{Effect, Effectful, Exit, Has, ScopedEffect, TraceSpan, Tracer, layer, service};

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

/// The spans a failed exit records, outermost last.
pub(crate) fn failure_spans<A, E>(exit: &Exit<A, E>) -> Vec<String> {
    exit.cause()
        .map(|cause| cause.annotations().spans().map(String::from).collect())
        .unwrap_or_default()
}

/// A tracer that keeps the name of every span it sees start.
#[derive(Default)]
pub(crate) struct StartedSpans(Mutex<Vec<String>>);

impl StartedSpans {
    pub(crate) fn names(&self) -> Vec<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Tracer for StartedSpans {
    fn span_started(&self, span: &TraceSpan) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(span.name().to_owned());
    }

    fn span_ended(&self, _span: &TraceSpan, _ended_at: SystemTime, _exit: &Exit<(), ()>) {}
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

/// A trait service: how a store's name reads in messages.
#[service]
pub(crate) trait Labels: Send + Sync {
    fn label(&self, name: &str) -> String;
}

/// Labels a store by its name in capitals.
pub(crate) struct Shouting;

impl Labels for Shouting {
    fn label(&self, name: &str) -> String {
        name.to_uppercase()
    }
}

/// Labels a store by its name in brackets.
#[derive(Clone)]
pub(crate) struct Bracketed;

impl Labels for Bracketed {
    fn label(&self, name: &str) -> String {
        format!("[{name}]")
    }
}

#[layer]
pub(crate) struct AppLayer(Store, Logger);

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

/// The store's name as the trait service labels it.
pub(crate) fn labelled<R: Has<Store> + Has<dyn Labels>>() -> Effect<String, String, R> {
    effect_std::effect! {
        let store = effect_std::yield_!(Store);
        let labels = effect_std::yield_!(dyn Labels);
        Ok(labels.label(store.name))
    }
}
