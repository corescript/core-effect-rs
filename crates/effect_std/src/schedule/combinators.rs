use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::progress::{lock, scale};
use super::{Schedule, ScheduleDecision, ScheduleMetadata, ScheduleStep};
use crate::Effectful;
use crate::cause::Done;
use crate::effect::Effect;

impl<Out, In, E, R> Schedule<Out, In, E, R>
where
    Out: Send + 'static,
    In: Clone + Send + Sync + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Transforms every output, including the final one, with `f`.
    pub fn map<Out2: Send + 'static>(
        self,
        f: impl Fn(ScheduleMetadata<In, Out>) -> Out2 + Send + Sync + 'static,
    ) -> Schedule<Out2, In, E, R> {
        self.map_effect(move |metadata| Effect::succeed_once(f(metadata)))
    }

    /// Transforms every output, including the final one, with the effect `f` builds.
    pub fn map_effect<Out2: Send + 'static>(
        self,
        f: impl Fn(ScheduleMetadata<In, Out>) -> Effect<Out2, E, R> + Send + Sync + 'static,
    ) -> Schedule<Out2, In, E, R> {
        self.map_outputs(In::clone, move |input, progress, output, delay| {
            f(progress.metadata(input, output, delay))
        })
    }

    /// Runs the effect `f` builds at each step that recurs, before the delay.
    pub fn tap<X: Send + 'static>(
        self,
        f: impl Fn(&ScheduleMetadata<In, Out>) -> Effect<X, E, R> + Send + Sync + 'static,
    ) -> Self {
        self.on_continue(In::clone, move |input, progress, output, delay| {
            let metadata = progress.metadata(input, output, delay);
            f(&metadata).zip_right(Effect::succeed_once(Ok((metadata.output, delay))))
        })
    }

    /// Recurs only while `predicate` holds for the metadata of each step that would recur, which
    /// includes the step's input; the first step it rejects stops with that step's output.
    ///
    /// ```
    /// use effect_std::{Effect, Effectful, Schedule};
    ///
    /// let busy: Effect<u8, &str> = Effect::fail("busy");
    /// let retried = busy.retry(Schedule::recurs(3).while_input(|meta| meta.input == "busy"));
    /// assert!(retried.run_sync().is_err());
    /// ```
    pub fn while_input(
        self,
        predicate: impl Fn(&ScheduleMetadata<In, Out>) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.on_continue(In::clone, move |input, progress, output, delay| {
            let metadata = progress.metadata(input, output, delay);
            let decision = if predicate(&metadata) {
                Ok((metadata.output, delay))
            } else {
                Err(Done(metadata.output))
            };
            Effect::succeed_once(decision)
        })
    }

    /// Replaces the delay of each step that recurs with the one the effect `f` builds.
    pub fn modify_delay(
        self,
        f: impl Fn(&ScheduleMetadata<In, Out>) -> Effect<Duration, E, R> + Send + Sync + 'static,
    ) -> Self {
        self.on_continue(In::clone, move |input, progress, output, delay| {
            let metadata = progress.metadata(input, output, delay);
            f(&metadata)
                .zip(Effect::succeed_once(metadata.output))
                .map(|(delay, output)| Ok((output, delay)))
        })
    }

    /// Adds the duration the effect `f` builds to the delay of each step that recurs.
    pub fn add_delay(
        self,
        f: impl Fn(&ScheduleMetadata<In, Out>) -> Effect<Duration, E, R> + Send + Sync + 'static,
    ) -> Self {
        self.modify_delay(move |metadata| {
            let delay = metadata.duration;
            f(metadata).map(move |extra| delay.saturating_add(extra))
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
    /// Scales each delay by a random factor in `0.8..1.2`, drawn from the context's
    /// [`Random`](crate::references::Random) generator.
    pub fn jittered(self) -> Self {
        self.on_continue(
            |_| (),
            |(), _, output, delay| {
                Effect::random_f64().zip(Effect::succeed_once(output)).map(move |(draw, output)| {
                    Ok((output, scale(delay, 0.8 * (1.0 - draw) + 1.2 * draw)))
                })
            },
        )
    }

    /// Recurs only while at most `times` steps have recurred (when given) and at most `duration`
    /// has elapsed since the first step (when given).
    pub fn up_to(self, times: Option<usize>, duration: Option<Duration>) -> Self {
        self.on_continue(
            |_| (),
            move |(), progress, output, delay| {
                let within = times.is_none_or(|times| progress.attempt <= times)
                    && duration.is_none_or(|duration| progress.elapsed <= duration);
                Effect::succeed_once(if within { Ok((output, delay)) } else { Err(Done(output)) })
            },
        )
    }

    /// Recurs while both schedules recur, with the longer of their delays, outputting it: Effect
    /// 4's `max`, formerly `intersect`. Stops with zero when either stops.
    pub fn max<Out2: Send + 'static>(
        self,
        other: Schedule<Out2, In, E, R>,
    ) -> Schedule<Duration, In, E, R> {
        self.combine_delays(other, |left, right| {
            left.zip(right).map(|(left, right)| left.max(right))
        })
    }

    /// Recurs while either schedule recurs, with the shorter delay of those that recur,
    /// outputting it: Effect 4's `min`, formerly `union`. Stops with zero when both stop.
    pub fn min<Out2: Send + 'static>(
        self,
        other: Schedule<Out2, In, E, R>,
    ) -> Schedule<Duration, In, E, R> {
        self.combine_delays(other, |left, right| match (left, right) {
            (Some(left), Some(right)) => Some(left.min(right)),
            (left, right) => left.or(right),
        })
    }

    /// Steps both schedules with each input and recurs with the delay `combine` chooses from
    /// their delays (`None` for a schedule that stopped), stopping with zero when it chooses
    /// none.
    fn combine_delays<Out2: Send + 'static>(
        self,
        other: Schedule<Out2, In, E, R>,
        combine: fn(Option<Duration>, Option<Duration>) -> Option<Duration>,
    ) -> Schedule<Duration, In, E, R> {
        Schedule::from_step(self.step.zip(other.step).map(move |(left, right)| {
            ScheduleStep::new(move |now, input| {
                left.decide(now, input).zip(right.decide(now, input)).map(move |(left, right)| {
                    match combine(delay_of(left), delay_of(right)) {
                        Some(delay) => Ok((delay, delay)),
                        None => Err(Done(Duration::ZERO)),
                    }
                })
            })
        }))
    }

    /// Runs `self` until it stops, then `other` from the same step, outputting `Err` of `self`'s
    /// outputs and `Ok` of `other`'s: Effect 4's `concatResult`, formerly `andThenEither`.
    pub fn concat_result<Out2: Send + 'static>(
        self,
        other: Schedule<Out2, In, E, R>,
    ) -> Schedule<Result<Out2, Out>, In, E, R> {
        Schedule::from_step(self.step.zip(other.step).map(|(first, second)| {
            let on_second = Arc::new(AtomicBool::new(false));
            ScheduleStep::new(move |now, input| {
                let then_second = second.decide(now, input).map(|decision| match decision {
                    Ok((output, delay)) => Ok((Ok(output), delay)),
                    Err(Done(output)) => Err(Done(Ok(output))),
                });
                if on_second.load(Ordering::Acquire) {
                    return then_second;
                }
                let on_second = Arc::clone(&on_second);
                first.decide(now, input).flat_map(move |decision| match decision {
                    Ok((output, delay)) => Effect::succeed_once(Ok((Err(output), delay))),
                    Err(Done(_)) => {
                        on_second.store(true, Ordering::Release);
                        then_second.clone()
                    }
                })
            })
        }))
    }

    /// Runs `self` until it stops, then `other` from the same step: Effect 4's `concat`,
    /// formerly `andThen`.
    pub fn concat(self, other: Self) -> Self {
        self.concat_result(other).map_outputs(
            |_| (),
            |(), _, output, _| match output {
                Ok(output) | Err(output) => Effect::succeed_once(output),
            },
        )
    }

    /// Outputs every output so far, this step's included.
    pub fn collect_outputs(self) -> Schedule<Vec<Out>, In, E, R>
    where
        Out: Clone,
    {
        Schedule::from_step(self.step.map(|inner| {
            let outputs = Arc::new(Mutex::new(Vec::new()));
            ScheduleStep::new(move |now, input| {
                let outputs = Arc::clone(&outputs);
                inner.decide(now, input).map(move |decision| {
                    let mut outputs = lock(&outputs);
                    match decision {
                        Ok((output, delay)) => {
                            outputs.push(output);
                            Ok((outputs.clone(), delay))
                        }
                        Err(Done(output)) => {
                            outputs.push(output);
                            Err(Done(outputs.clone()))
                        }
                    }
                })
            })
        }))
    }
}

/// The delay of a decision to recur; `None` for a decision to stop.
fn delay_of<Out>(decision: ScheduleDecision<Out>) -> Option<Duration> {
    decision.ok().map(|(_, delay)| delay)
}
