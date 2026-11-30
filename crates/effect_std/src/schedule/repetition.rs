use super::{Schedule, ScheduleDriver};
use crate::cause::{Cause, Done};
use crate::convert::fail_once;
use crate::effect::Effect;

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs the effect again after each recoverable failure while `schedule` recurs, feeding it
    /// each error and waiting its delays on the context's clock; fails with the last error once
    /// the schedule stops.
    ///
    /// Causes with only typed failures and interruptions are recoverable; a cause with a defect
    /// fails at once. A failure of the schedule's own effects fails the whole effect.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use std::sync::atomic::{AtomicU32, Ordering};
    /// use effect_std::{Effect, Schedule};
    ///
    /// let attempts = Arc::new(AtomicU32::new(0));
    /// let counted = Arc::clone(&attempts);
    /// let flaky: Effect<&str, String> = Effect::try_sync(move || {
    ///     if counted.fetch_add(1, Ordering::SeqCst) < 2 { Err("busy".to_owned()) } else { Ok("done") }
    /// });
    ///
    /// assert_eq!(flaky.retry(Schedule::recurs(5)).run_sync().ok(), Some("done"));
    /// assert_eq!(attempts.load(Ordering::SeqCst), 3);
    /// ```
    #[must_use]
    pub fn retry<Out: Send + 'static>(self, schedule: Schedule<Out, E, E, R>) -> Self {
        schedule.to_step_with_sleep().flat_map(move |driver| retrying(self.clone(), driver))
    }

    /// Runs the effect again after each recoverable failure, at most `times` more times, without
    /// delay; fails with the last error after that.
    #[must_use]
    pub fn retry_n(self, times: usize) -> Self {
        self.retry(Schedule::recurs(times))
    }

    /// Runs the effect again after each success while `schedule` recurs, feeding it each value
    /// and waiting its delays on the context's clock; succeeds with the schedule's final output.
    /// The first failure ends the repetition.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use std::sync::atomic::{AtomicU32, Ordering};
    /// use effect_std::{Effect, Schedule};
    ///
    /// let runs = Arc::new(AtomicU32::new(0));
    /// let counted = Arc::clone(&runs);
    /// let tick: Effect<u32> = Effect::sync(move || counted.fetch_add(1, Ordering::SeqCst) + 1);
    ///
    /// assert_eq!(tick.repeat(Schedule::recurs(2)).run_sync().ok(), Some(2));
    /// assert_eq!(runs.load(Ordering::SeqCst), 3);
    /// ```
    #[must_use]
    pub fn repeat<Out: Send + 'static>(
        self,
        schedule: Schedule<Out, A, E, R>,
    ) -> Effect<Out, E, R> {
        self.repeat_finishing(schedule, |_, output| output)
    }

    /// Runs the effect `times` more times after its first success, without delay, succeeding with
    /// the last value. The first failure ends the repetition.
    #[must_use]
    pub fn repeat_n(self, times: usize) -> Self {
        self.repeat_finishing(Schedule::recurs(times), |last, _| last)
    }

    /// Repeats as [`Effect::repeat`] does, ending with what `finish` makes of the last value and
    /// the schedule's final output.
    fn repeat_finishing<Out: Send + 'static, B: Send + 'static>(
        self,
        schedule: Schedule<Out, A, E, R>,
        finish: fn(A, Out) -> B,
    ) -> Effect<B, E, R> {
        schedule
            .to_step_with_sleep()
            .flat_map(move |driver| repeating(self.clone(), driver, finish))
    }
}

/// Runs `effect`, then again after each recoverable failure while `driver` recurs.
fn retrying<A, E, R, Out>(
    effect: Effect<A, E, R>,
    driver: ScheduleDriver<Out, E, E, R>,
) -> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
    Out: Send + 'static,
{
    let again = effect.clone();
    effect.catch_cause(move |cause: Cause<E>| {
        if !cause.is_recoverable() {
            return Effect::from_raw_unchecked(fail_once(cause));
        }
        let error = match cause.into_error() {
            Ok(error) => error,
            Err(cause) => return Effect::from_raw_unchecked(fail_once(cause)),
        };
        let (again, next) = (again.clone(), driver.clone());
        driver.step_keeping(error).flat_map(move |(error, decision)| match decision {
            Ok(_) => retrying(again.clone(), next.clone()),
            Err(Done(_)) => Effect::from_raw_unchecked(fail_once(Cause::fail(error))),
        })
    })
}

/// Runs `effect`, then again after each success while `driver` recurs, ending with what
/// `finish` makes of the last value and the final output.
fn repeating<A, E, R, Out, B>(
    effect: Effect<A, E, R>,
    driver: ScheduleDriver<Out, A, E, R>,
    finish: fn(A, Out) -> B,
) -> Effect<B, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
    Out: Send + 'static,
    B: Send + 'static,
{
    let again = effect.clone();
    effect.flat_map(move |value| {
        let (again, next) = (again.clone(), driver.clone());
        driver.step_keeping(value).flat_map(move |(value, decision)| match decision {
            Ok(_) => repeating(again.clone(), next.clone(), finish),
            Err(Done(output)) => Effect::succeed_once(finish(value, output)),
        })
    })
}
