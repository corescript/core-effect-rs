//! The progress of one schedule run, and the step-building helpers constructors and combinators
//! share.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use super::{Schedule, ScheduleDecision, ScheduleMetadata, ScheduleStep};
use crate::Effectful;
use crate::cause::Done;
use crate::effect::Effect;

/// How far a run has come at one step.
#[derive(Debug, Clone, Copy)]
pub(super) struct Progress {
    /// The number of inputs so far, this one included.
    pub(super) attempt: usize,
    /// The time of this step.
    pub(super) now: SystemTime,
    /// The time since the run's first step.
    pub(super) elapsed: Duration,
}

impl Progress {
    /// The metadata of this step, with a copy of `input`.
    pub(super) fn metadata<In: Clone, Out>(
        self,
        input: &In,
        output: Out,
        duration: Duration,
    ) -> ScheduleMetadata<In, Out> {
        ScheduleMetadata {
            input: input.clone(),
            output,
            attempt: self.attempt,
            duration,
            elapsed: self.elapsed,
        }
    }
}

/// Counts a run's steps and remembers when the first one happened.
#[derive(Debug, Default)]
pub(super) struct Attempts {
    count: usize,
    start: Option<SystemTime>,
}

impl Attempts {
    /// Records a step at `now`.
    pub(super) fn record(&mut self, now: SystemTime) -> Progress {
        self.count = self.count.saturating_add(1);
        let start = *self.start.get_or_insert(now);
        Progress {
            attempt: self.count,
            now,
            elapsed: now.duration_since(start).unwrap_or_default(),
        }
    }
}

/// Locks `mutex`, ignoring poisoning: a panic inside a step leaves the run's state usable.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `duration` scaled by `factor`, saturating at zero and [`Duration::MAX`].
pub(super) fn scale(duration: Duration, factor: f64) -> Duration {
    let seconds = duration.as_secs_f64() * factor;
    if seconds.is_nan() || seconds <= 0.0 {
        return Duration::ZERO;
    }
    Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)
}

/// The remainder of `dividend` divided by a nonzero `divisor`.
pub(super) fn remainder(dividend: Duration, divisor: Duration) -> Duration {
    const NANOS_PER_SECOND: u128 = 1_000_000_000;
    let nanos = dividend.as_nanos() % divisor.as_nanos().max(1);
    let seconds = u64::try_from(nanos / NANOS_PER_SECOND).unwrap_or(u64::MAX);
    let subsec = u32::try_from(nanos % NANOS_PER_SECOND).unwrap_or(0);
    Duration::new(seconds, subsec)
}

type Next<Out, Out2, C, E, R> = dyn Fn(
        &C,
        &Mutex<Attempts>,
        SystemTime,
        ScheduleDecision<Out>,
    ) -> Effect<ScheduleDecision<Out2>, E, R>
    + Send
    + Sync;

impl<Out, In, E, R> Schedule<Out, In, E, R>
where
    Out: Send + 'static,
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// A schedule deciding synchronously from per-run state, which `init` creates at the start of
    /// each run, and the progress of each step.
    pub(super) fn stateful<S: Send + 'static>(
        init: impl Fn() -> S + Send + Sync + 'static,
        decide: impl Fn(&mut S, Progress) -> ScheduleDecision<Out> + Send + Sync + 'static,
    ) -> Self {
        let decide = Arc::new(decide);
        Self::from_step(Effect::sync(move || {
            let run = Arc::new(Mutex::new((Attempts::default(), init())));
            let decide = Arc::clone(&decide);
            ScheduleStep::new(move |now, _: &In| {
                let (run, decide) = (Arc::clone(&run), Arc::clone(&decide));
                Effect::sync(move || {
                    let mut run = lock(&run);
                    let (attempts, state) = &mut *run;
                    let progress = attempts.record(now);
                    decide(state, progress)
                })
            })
        }))
    }

    /// The schedule that runs `self`'s step, then the effect `next` builds from its decision,
    /// what `capture` kept of the input, and the run's step counter.
    fn then_decide<Out2, C>(
        self,
        capture: impl Fn(&In) -> C + Send + Sync + 'static,
        next: Arc<Next<Out, Out2, C, E, R>>,
    ) -> Schedule<Out2, In, E, R>
    where
        Out2: Send + 'static,
        C: Send + Sync + 'static,
    {
        let capture = Arc::new(capture);
        Schedule::from_step(self.step.map(move |inner: ScheduleStep<Out, In, E, R>| {
            let attempts = Arc::new(Mutex::new(Attempts::default()));
            let (capture, next) = (Arc::clone(&capture), Arc::clone(&next));
            ScheduleStep::new(move |now, input| {
                let captured = capture(input);
                let (attempts, next) = (Arc::clone(&attempts), Arc::clone(&next));
                inner
                    .decide(now, input)
                    .flat_map(move |decision| next(&captured, &attempts, now, decision))
            })
        }))
    }

    /// Rewrites each decision to recur with the effect `f` builds from what `capture` kept of the
    /// input, the step's progress, the output, and the delay. Decisions to stop pass through and
    /// do not count as steps, as in Effect's `while`, `tap`, and `modifyDelay`.
    pub(super) fn on_continue<C: Send + Sync + 'static>(
        self,
        capture: impl Fn(&In) -> C + Send + Sync + 'static,
        f: impl Fn(&C, Progress, Out, Duration) -> Effect<ScheduleDecision<Out>, E, R>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.then_decide(
            capture,
            Arc::new(
                move |captured: &C, attempts: &Mutex<Attempts>, now, decision| match decision {
                    Ok((output, delay)) => f(captured, lock(attempts).record(now), output, delay),
                    Err(done) => Effect::succeed_once(Err(done)),
                },
            ),
        )
    }

    /// Maps every output, whether the schedule recurs or stops, with the effect `f` builds from
    /// what `capture` kept of the input, the step's progress, the output, and the delay (zero when
    /// stopping), as in Effect's `map`.
    pub(super) fn map_outputs<Out2: Send + 'static, C: Send + Sync + 'static>(
        self,
        capture: impl Fn(&In) -> C + Send + Sync + 'static,
        f: impl Fn(&C, Progress, Out, Duration) -> Effect<Out2, E, R> + Send + Sync + 'static,
    ) -> Schedule<Out2, In, E, R> {
        self.then_decide(
            capture,
            Arc::new(move |captured: &C, attempts: &Mutex<Attempts>, now, decision| {
                let progress = lock(attempts).record(now);
                match decision {
                    Ok((output, delay)) => {
                        f(captured, progress, output, delay).map(move |output| Ok((output, delay)))
                    }
                    Err(Done(output)) => f(captured, progress, output, Duration::ZERO)
                        .map(|output| Err(Done(output))),
                }
            }),
        )
    }
}
