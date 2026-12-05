use std::time::Duration;

use super::cron::{Cron, CronParseError};
use super::progress::{remainder, scale};
use super::{Schedule, ScheduleStep};
use crate::cause::Done;
use crate::effect::Effect;

impl<In, E, R> Schedule<usize, In, E, R>
where
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Recurs forever without delay, outputting the number of recurrences so far: 0, 1, 2, ….
    pub fn forever() -> Self {
        Self::spaced(Duration::ZERO)
    }

    /// Recurs `times` times without delay, outputting the number of recurrences so far; the step
    /// after the last recurrence stops with `times`.
    pub fn recurs(times: usize) -> Self {
        Self::forever().up_to(Some(times), None)
    }

    /// Recurs forever, waiting `duration` after each step, outputting the number of recurrences
    /// so far.
    pub fn spaced(duration: Duration) -> Self {
        Self::stateful(|| (), move |(), progress| Ok((progress.attempt - 1, duration)))
    }

    /// Recurs forever on a fixed `interval` measured from the first step, so the time each run
    /// takes counts against the wait. A step that comes more than an interval late recurs at
    /// once instead of running the missed recurrences. Outputs the number of recurrences so far.
    pub fn fixed(interval: Duration) -> Self {
        // The end of the last wait, as an offset from the first step.
        Self::stateful(
            || Duration::ZERO,
            move |last_run, progress| {
                let recurrences = progress.attempt - 1;
                if interval.is_zero() {
                    return Ok((recurrences, Duration::ZERO));
                }
                if progress.attempt == 1 {
                    *last_run = interval;
                    return Ok((recurrences, interval));
                }
                let since_start = progress.elapsed;
                let running_behind = since_start > last_run.saturating_add(interval);
                let boundary = interval - remainder(since_start, interval);
                let delay = if running_behind { Duration::ZERO } else { boundary };
                *last_run = since_start.saturating_add(delay);
                Ok((recurrences, delay))
            },
        )
    }

    /// Recurs forever, waiting until the end of the current `interval`-long window measured from
    /// the first step (a whole interval when a step falls on a boundary). Outputs the number of
    /// recurrences so far.
    pub fn windowed(interval: Duration) -> Self {
        Self::stateful(
            || (),
            move |(), progress| {
                let delay = if interval.is_zero() {
                    Duration::ZERO
                } else {
                    interval - remainder(progress.elapsed, interval)
                };
                Ok((progress.attempt - 1, delay))
            },
        )
    }
}

impl<In, E, R> Schedule<Duration, In, E, R>
where
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Recurs forever with delays `base`, `base * factor`, `base * factor²`, …, outputting each
    /// delay. Delays saturate at zero and [`Duration::MAX`].
    pub fn exponential(base: Duration, factor: f64) -> Self {
        Self::stateful(
            || (),
            move |(), progress| {
                let delay = scale(base, factor.powf((progress.attempt - 1) as f64));
                Ok((delay, delay))
            },
        )
    }

    /// Recurs forever with delays following the Fibonacci sequence scaled by `one`: `one`, `one`,
    /// `2 * one`, `3 * one`, `5 * one`, …, outputting each delay.
    pub fn fibonacci(one: Duration) -> Self {
        Self::stateful(
            move || (Duration::ZERO, one),
            |(previous, current), _| {
                let delay = *current;
                (*previous, *current) = (delay, previous.saturating_add(delay));
                Ok((delay, delay))
            },
        )
    }

    /// Recurs forever with delays growing linearly: `base`, `2 * base`, `3 * base`, …,
    /// outputting each delay.
    pub fn linear(base: Duration) -> Self {
        Self::stateful(
            || (),
            move |(), progress| {
                let delay = u32::try_from(progress.attempt)
                    .ok()
                    .and_then(|attempt| base.checked_mul(attempt))
                    .unwrap_or(Duration::MAX);
                Ok((delay, delay))
            },
        )
    }

    /// Recurs once after `delay`, outputting it; the step after that stops with zero.
    pub fn from_delay(delay: Duration) -> Self {
        Self::stateful(
            || (),
            move |(), progress| {
                if progress.attempt == 1 { Ok((delay, delay)) } else { Err(Done(Duration::ZERO)) }
            },
        )
    }

    /// Recurs without delay while the time since the first step is at most `duration`,
    /// outputting that elapsed time.
    pub fn during(duration: Duration) -> Self {
        Self::stateful(
            || (),
            move |(), progress| {
                let elapsed = progress.elapsed;
                if elapsed > duration { Err(Done(elapsed)) } else { Ok((elapsed, Duration::ZERO)) }
            },
        )
    }

    /// Recurs at each instant matching the cron `expression`, waiting until the next match
    /// strictly after each step and outputting that wait. See [`Cron`] for the syntax. Stops
    /// with zero if the expression never matches again.
    ///
    /// ```
    /// use std::time::Duration;
    /// use effect_std::Schedule;
    ///
    /// let weekday_mornings: Schedule<Duration> = Schedule::cron("0 9 * * MON-FRI")?;
    /// # let _ = weekday_mornings;
    /// # Ok::<(), effect_std::CronParseError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns a [`CronParseError`] when `expression` is not a valid cron expression.
    pub fn cron(expression: &str) -> Result<Self, CronParseError> {
        Cron::parse(expression).map(Self::from_cron)
    }

    /// Recurs at each instant `cron` matches, like [`Schedule::cron`]. A [`Cron`] also converts
    /// into this schedule with `From`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use effect_std::{Cron, Schedule};
    ///
    /// let hourly: Cron = "0 * * * *".parse()?;
    /// let schedule: Schedule<Duration> = hourly.into();
    /// # let _ = schedule;
    /// # Ok::<(), effect_std::CronParseError>(())
    /// ```
    pub fn from_cron(cron: Cron) -> Self {
        Self::stateful(
            || (),
            move |(), progress| match cron.next_after(progress.now) {
                Some(next) => {
                    let delay = next.duration_since(progress.now).unwrap_or_default();
                    Ok((delay, delay))
                }
                None => Err(Done(Duration::ZERO)),
            },
        )
    }
}

/// The schedule recurring at each instant the expression matches, like
/// [`Schedule::from_cron`].
impl<In, E, R> From<Cron> for Schedule<Duration, In, E, R>
where
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    fn from(cron: Cron) -> Self {
        Self::from_cron(cron)
    }
}

impl<In, E, R> Schedule<(), In, E, R>
where
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Recurs once without delay; the step after that stops.
    pub fn once() -> Self {
        Schedule::recurs(1).map_outputs(|_| (), |(), _, _, _| Effect::succeed(()))
    }
}

impl<In, E, R> Schedule<In, In, E, R>
where
    In: Clone + Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Recurs forever without delay, outputting each input.
    pub fn identity() -> Self {
        Self::from_step(Effect::sync(|| {
            ScheduleStep::new(|_, input: &In| {
                Effect::succeed_once(Ok((input.clone(), Duration::ZERO)))
            })
        }))
    }
}

impl<Out, In, E, R> Schedule<Out, In, E, R>
where
    Out: Clone + Send + Sync + 'static,
    In: 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Recurs forever without delay, outputting `initial`, then `next(&initial)`, then the next
    /// state after that, and so on.
    pub fn unfold(initial: Out, next: impl Fn(&Out) -> Out + Send + Sync + 'static) -> Self {
        Self::stateful(
            move || initial.clone(),
            move |state, _| {
                let following = next(state);
                Ok((std::mem::replace(state, following), Duration::ZERO))
            },
        )
    }
}
