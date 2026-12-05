use std::convert::Infallible;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use effect_std::runtime::{BoxFuture, Clock};
use effect_std::{
    Context, Effect, Effectful, Exit, FiberId, LogEntry, Logger, NoRequirements, RunError,
    TraceSpan, Tracer, references,
};
use tokio::sync::watch;

pub(crate) type Plain<A, E = Infallible> = Effect<A, E, NoRequirements>;

/// How long a test waits for something that must happen before deciding it never will.
pub(crate) const PATIENCE: Duration = Duration::from_secs(5);

/// The time the test clock starts at: 2026-11-30T19:59:39.428Z.
pub(crate) fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_796_068_779_428)
}

/// A logger that keeps every entry it receives.
#[derive(Default)]
pub(crate) struct CapturingLogger(Mutex<Vec<LogEntry>>);

impl Logger for CapturingLogger {
    fn log(&self, entry: &LogEntry) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(entry.clone());
    }
}

impl CapturingLogger {
    pub(crate) fn entries(&self) -> Vec<LogEntry> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn messages(&self) -> Vec<String> {
        self.entries().iter().map(|entry| entry.message().to_owned()).collect()
    }
}

/// A clock that starts at [`start`] and moves only when a fiber sleeps on it: each sleep
/// advances it by the slept duration and completes at once.
pub(crate) struct SteppingClock(Mutex<SystemTime>);

impl Clock for SteppingClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) += duration;
        Box::pin(async {})
    }
}

/// A span start or end a tracer saw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpanEvent {
    pub(crate) name: String,
    pub(crate) fiber: FiberId,
    pub(crate) at: SystemTime,
    /// `None` for a start; for an end, how the span's effect exited.
    pub(crate) ended: Option<&'static str>,
}

/// A tracer that keeps every span start and end it sees.
#[derive(Default)]
pub(crate) struct RecordingTracer(Mutex<Vec<SpanEvent>>);

impl RecordingTracer {
    pub(crate) fn events(&self) -> Vec<SpanEvent> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn record(&self, span: &TraceSpan, at: SystemTime, ended: Option<&'static str>) {
        let event = SpanEvent { name: span.name().to_owned(), fiber: span.fiber_id(), at, ended };
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(event);
    }
}

impl Tracer for RecordingTracer {
    fn span_started(&self, span: &TraceSpan) {
        self.record(span, span.started_at(), None);
    }

    fn span_ended(&self, span: &TraceSpan, ended_at: SystemTime, exit: &Exit<(), ()>) {
        let outcome = if exit.is_success() {
            "succeeded"
        } else if exit.has_interruption() {
            "interrupted"
        } else {
            "failed"
        };
        self.record(span, ended_at, Some(outcome));
    }
}

/// A capturing logger, a recording tracer, and a stepping clock to run effects with.
pub(crate) struct Observed {
    pub(crate) logger: Arc<CapturingLogger>,
    pub(crate) tracer: Arc<RecordingTracer>,
    clock: Arc<SteppingClock>,
}

impl Observed {
    pub(crate) fn new() -> Self {
        Self {
            logger: Arc::default(),
            tracer: Arc::default(),
            clock: Arc::new(SteppingClock(Mutex::new(start()))),
        }
    }

    /// Runs `effect` with this logger, tracer, and clock in its context.
    pub(crate) async fn run<A, E>(&self, effect: Plain<A, E>) -> Result<A, RunError<E>>
    where
        A: Send + 'static,
        E: Send + Sync + 'static,
    {
        let context = Context::empty()
            .with_reference::<references::Logger>(self.logger.clone())
            .with_reference::<references::Tracer>(self.tracer.clone())
            .with_reference::<references::Clock>(self.clock.clone());
        let run = tokio::time::timeout(PATIENCE, effect.provide_context(context).run()).await;
        run.unwrap_or_else(|_| panic!("the effect did not finish within {PATIENCE:?}"))
    }
}

/// Runs `effect` on a forked child fiber, succeeding with the child's id and exit.
pub(crate) fn on_child<A, E>(effect: Plain<A, E>) -> Plain<(FiberId, Exit<A, E>)>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    effect.fork_child().flat_map(|fiber| {
        let id = fiber.id();
        fiber.await_exit().map(move |exit| (id, exit))
    })
}

/// A one-way switch tests use to order fibers deterministically instead of sleeping.
#[derive(Clone)]
pub(crate) struct Gate(Arc<watch::Sender<bool>>);

impl Gate {
    pub(crate) fn new() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }

    pub(crate) fn opening<E: Send + Sync + 'static, R: 'static>(&self) -> Effect<(), E, R> {
        let gate = Arc::clone(&self.0);
        Effect::sync(move || {
            gate.send_replace(true);
        })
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
