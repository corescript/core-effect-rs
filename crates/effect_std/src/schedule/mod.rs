mod calendar;
mod combinators;
mod constructors;
mod cron;
mod cron_field;
mod progress;
mod repetition;

use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

pub use cron::{Cron, CronField, CronParseError};
pub(crate) use repetition::{repeating, retrying};

use crate::Effectful;
use crate::cause::Done;
use crate::effect::Effect;
use crate::references;
use crate::requirements::NoRequirements;

/// What a schedule decides after an input: `Ok((output, delay))` to recur after `delay`, or
/// `Err(Done(output))` to stop with a final output.
pub type ScheduleDecision<Out> = Result<(Out, Duration), Done<Out>>;

/// A recurrence policy: after each input it decides whether to recur, after what delay, and
/// with what output, following Effect 4's relative-duration `Schedule`.
///
/// - `Out` is what the schedule outputs at each step; [`Effectful::repeat`] ends with the last
///   one.
/// - `In` is what the schedule is fed: the value of each run for [`Effectful::repeat`], the
///   error of each failure for [`Effectful::retry`].
/// - `E` and `R` are the failure and environment of any effects the schedule itself runs.
///
/// A schedule is a description: each use starts a fresh run with its own state, counting attempts
/// from one and measuring elapsed time from the first input with the context's clock. A [`Cron`]
/// converts into the schedule [`Schedule::from_cron`] builds.
///
/// ```
/// use std::time::Duration;
/// use effect_std::{Effect, Effectful, Schedule};
///
/// let flaky: Effect<u8, String> = Effect::fail(String::from("busy"));
/// // Up to three retries, waiting 100 ms, 200 ms, then 400 ms. Constructors are generic over the
/// // input, failure, and environment, so the schedule takes the effect's error as its input.
/// let backoff = Schedule::exponential(Duration::from_millis(100), 2.0).up_to(Some(3), None);
/// let _retried: Effect<u8, String> = flaky.retry(backoff);
/// ```
#[must_use = "a schedule does nothing until an effect repeats or retries with it"]
pub struct Schedule<Out, In = (), E = Infallible, R = NoRequirements> {
    step: Effect<ScheduleStep<Out, In, E, R>, E, R>,
}

type StepFn<Out, In, E, R> =
    dyn Fn(SystemTime, &In) -> Effect<ScheduleDecision<Out>, E, R> + Send + Sync;

/// The step function of one run of a [`Schedule`]: given the current time and an input, an effect
/// deciding what the schedule does next.
///
/// Calling [`decide`](ScheduleStep::decide) only builds the effect; the run's state advances
/// when that effect runs. Steps built with [`ScheduleStep::new`] should keep that contract.
pub struct ScheduleStep<Out, In, E = Infallible, R = NoRequirements> {
    decide: Arc<StepFn<Out, In, E, R>>,
}

/// One run of a [`Schedule`] that reads the clock and sleeps: what
/// [`Schedule::to_step_with_sleep`] produces and [`Effectful::repeat`] and [`Effectful::retry`]
/// drive.
pub struct ScheduleDriver<Out, In, E = Infallible, R = NoRequirements> {
    step: ScheduleStep<Out, In, E, R>,
}

/// An input handed back with what a [`ScheduleDriver`] decided after it.
type Kept<In, Out> = (In, Result<Out, Done<Out>>);

/// What a schedule combinator knows about a step: the input, the output and delay the schedule
/// decided, and the run's progress.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScheduleMetadata<In, Out> {
    /// The input of this step.
    pub input: In,
    /// The output the schedule decided.
    pub output: Out,
    /// The number of inputs so far, this one included: one at the first step.
    pub attempt: usize,
    /// The delay the schedule decided; zero when it stopped.
    pub duration: Duration,
    /// The time since the first input of this run, on the context's clock.
    pub elapsed: Duration,
}

impl<Out, In, E, R> ScheduleStep<Out, In, E, R>
where
    Out: Send + 'static,
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// A step function deciding with `decide`.
    #[must_use]
    pub fn new(
        decide: impl Fn(SystemTime, &In) -> Effect<ScheduleDecision<Out>, E, R> + Send + Sync + 'static,
    ) -> Self {
        Self { decide: Arc::new(decide) }
    }

    /// The effect deciding what the schedule does after `input` at time `now`.
    pub fn decide(&self, now: SystemTime, input: &In) -> Effect<ScheduleDecision<Out>, E, R> {
        (self.decide)(now, input)
    }
}

impl<Out, In, E, R> ScheduleDriver<Out, In, E, R>
where
    Out: Send + 'static,
    In: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Feeds `input` at the clock's current time; when the schedule recurs, sleeps for its delay
    /// on the context's clock and succeeds with `Ok(output)`, otherwise with `Err(Done(output))`
    /// at once. A zero delay does not sleep. The effect owns `input`, so it runs once; running it
    /// again dies.
    pub fn step(&self, input: In) -> Effect<Result<Out, Done<Out>>, E, R> {
        self.step_keeping(input).map(|(_, decision)| decision)
    }

    /// Like [`ScheduleDriver::step`], also handing the input back.
    pub(crate) fn step_keeping(&self, input: In) -> Effect<Kept<In, Out>, E, R> {
        let step = self.step.clone();
        now().zip(Effect::succeed_once(input)).flat_map(move |(now, input)| {
            step.decide(now, &input).zip(Effect::succeed_once(input)).flat_map(
                |(decision, input)| match decision {
                    Ok((output, delay)) if delay.is_zero() => {
                        Effect::succeed_once((input, Ok(output)))
                    }
                    Ok((output, delay)) => {
                        Effect::sleep(delay).zip_right(Effect::succeed_once((input, Ok(output))))
                    }
                    Err(done) => Effect::succeed_once((input, Err(done))),
                },
            )
        })
    }
}

impl<Out, In, E, R> Schedule<Out, In, E, R>
where
    Out: Send + 'static,
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// A schedule whose runs each start by running `step` to build their step function.
    ///
    /// ```
    /// use std::time::Duration;
    /// use effect_std::{Done, Effect, Schedule, ScheduleStep};
    ///
    /// // Recurs while the input is positive, waiting that many seconds.
    /// let countdown: Schedule<u64, u64> = Schedule::from_step(Effect::sync(|| {
    ///     ScheduleStep::new(|_now, input: &u64| {
    ///         let input = *input;
    ///         Effect::sync(move || {
    ///             if input > 0 { Ok((input, Duration::from_secs(input))) } else { Err(Done(input)) }
    ///         })
    ///     })
    /// }));
    /// # let _ = countdown;
    /// ```
    pub fn from_step(step: Effect<ScheduleStep<Out, In, E, R>, E, R>) -> Self {
        Self { step }
    }

    /// The effect that starts a run of this schedule, succeeding with its step function.
    pub fn to_step(&self) -> Effect<ScheduleStep<Out, In, E, R>, E, R> {
        self.step.clone()
    }

    /// The effect that starts a run of this schedule, succeeding with a driver that reads the
    /// context's clock and sleeps for each delay.
    pub fn to_step_with_sleep(&self) -> Effect<ScheduleDriver<Out, In, E, R>, E, R>
    where
        In: Send,
    {
        self.to_step().map(|step| ScheduleDriver { step })
    }
}

/// The current time on the context's clock.
fn now<E: Send + Sync + 'static, R: 'static>() -> Effect<SystemTime, E, R> {
    Effect::<(), E, R>::reference::<references::Clock>().map(|clock| clock.now())
}

impl<Out, In, E, R> Clone for Schedule<Out, In, E, R> {
    fn clone(&self) -> Self {
        Self { step: self.step.clone() }
    }
}

impl<Out, In, E, R> Clone for ScheduleStep<Out, In, E, R> {
    fn clone(&self) -> Self {
        Self { decide: Arc::clone(&self.decide) }
    }
}

impl<Out, In, E, R> Clone for ScheduleDriver<Out, In, E, R> {
    fn clone(&self) -> Self {
        Self { step: self.step.clone() }
    }
}

impl<Out, In, E, R> fmt::Debug for Schedule<Out, In, E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Schedule").finish_non_exhaustive()
    }
}

impl<Out, In, E, R> fmt::Debug for ScheduleStep<Out, In, E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScheduleStep").finish_non_exhaustive()
    }
}

impl<Out, In, E, R> fmt::Debug for ScheduleDriver<Out, In, E, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScheduleDriver").finish_non_exhaustive()
    }
}
