use super::ScheduleDriver;
use crate::Effectful;
use crate::cause::{Cause, Done};
use crate::convert::fail_once;
use crate::effect::Effect;

/// Runs `effect`, then again after each recoverable failure while `driver` recurs.
pub(crate) fn retrying<A, E, R, Out>(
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
pub(crate) fn repeating<A, E, R, Out, B>(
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
