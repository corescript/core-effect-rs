use std::sync::Arc;
use std::time::SystemTime;

use effect_rt::{Effect as RawEffect, Exit as RawExit, FiberId, references as keys};

use crate::context::Reference;
use crate::convert::cause_from_raw;
use crate::exit::Exit;
use crate::references;

/// Observes the spans effects run in with [`Effectful::with_span`](crate::Effectful::with_span).
///
/// The running fiber's tracer is the [`references::Tracer`](crate::references::Tracer)
/// reference, [`NoopTracer`] by default. Each span starts when its effect starts and ends when
/// the effect exits, however it exits: success, failure, defect, or interruption. Both calls run
/// synchronously on the span's fiber, uninterruptibly, with times read from the fiber's clock.
pub trait Tracer: Send + Sync + 'static {
    /// The span started.
    fn span_started(&self, span: &TraceSpan);

    /// The span ended at `ended_at`; `exit` is how its effect exited, with typed failures
    /// replaced by `()`.
    fn span_ended(&self, span: &TraceSpan, ended_at: SystemTime, exit: &Exit<(), ()>);
}

/// The default [`Tracer`]: ignores every span.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopTracer;

impl Tracer for NoopTracer {
    fn span_started(&self, _span: &TraceSpan) {}

    fn span_ended(&self, _span: &TraceSpan, _ended_at: SystemTime, _exit: &Exit<(), ()>) {}
}

/// A span as a [`Tracer`] sees it: its name, the fiber running it, and when it started.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TraceSpan {
    name: Arc<str>,
    fiber_id: FiberId,
    started_at: SystemTime,
}

impl TraceSpan {
    /// The span's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The fiber running the span's effect.
    #[must_use]
    pub fn fiber_id(&self) -> FiberId {
        self.fiber_id
    }

    /// When the span started, on its fiber's clock.
    #[must_use]
    pub fn started_at(&self) -> SystemTime {
        self.started_at
    }
}

/// `effect` inside the span `name`: failures passing out of it record the span, and the fiber's
/// tracer, when the context sets one, sees the span start and end.
pub(crate) fn traced(effect: RawEffect, name: Arc<str>) -> RawEffect {
    let spanned = effect.with_span(Arc::clone(&name));
    RawEffect::with_fiber(move |fiber| {
        match fiber.context().get_as::<Arc<dyn Tracer>>(references::Tracer::ID) {
            Some(tracer) => reported(spanned.clone(), Arc::clone(&name), Arc::clone(&*tracer)),
            None => spanned.clone(),
        }
    })
}

/// `spanned`, reporting its start and end to `tracer`. The span starts inside the uninterruptible
/// region that installs its end, so interruption cannot slip between the two.
fn reported(spanned: RawEffect, name: Arc<str>, tracer: Arc<dyn Tracer>) -> RawEffect {
    RawEffect::uninterruptible_mask(move |restore| {
        let body = restore.apply(spanned.clone());
        let (name, tracer) = (Arc::clone(&name), Arc::clone(&tracer));
        RawEffect::with_fiber(move |fiber| {
            let clock = keys::clock(&fiber.context());
            let span = TraceSpan {
                name: Arc::clone(&name),
                fiber_id: fiber.id(),
                started_at: clock.now(),
            };
            tracer.span_started(&span);
            let tracer = Arc::clone(&tracer);
            body.clone().on_exit(move |exit| {
                tracer.span_ended(&span, clock.now(), &erased(exit));
                RawEffect::unit()
            })
        })
    })
}

/// How `exit` ended, without its values.
fn erased(exit: &RawExit) -> Exit<(), ()> {
    match exit {
        RawExit::Success(_) => Exit::Success(()),
        RawExit::Failure(cause) => Exit::Failure(cause_from_raw(cause.erase_failures())),
    }
}
