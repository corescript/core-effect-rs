use std::mem;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::cause::RawCause;
use crate::context::RawContext;
use crate::defect::Defect;
use crate::effect::{AsyncStart, RawEffect};
use crate::exit::RawExit;
use crate::fiber::RawFiber;
use crate::fork::spawn;
use crate::references;
use crate::sync::lock;
use crate::value::RawValue;

/// How many effects a combinator such as [`RawEffect::all`] runs at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Concurrency {
    /// One at a time on the running fiber.
    #[default]
    Sequential,
    /// At most this many at once, each on its own child fiber; `0` and `1` mean one at a time.
    Bounded(usize),
    /// All at once, each on its own child fiber.
    Unbounded,
    /// Whatever the `effect/CurrentConcurrency` reference says.
    Inherit,
}

impl Concurrency {
    /// The most effects to run at once in `context`, or `None` when unbounded.
    fn limit(self, context: &RawContext) -> Option<usize> {
        match self {
            Self::Sequential => Some(1),
            Self::Bounded(limit) => Some(limit.max(1)),
            Self::Unbounded => None,
            Self::Inherit => match references::current_concurrency(context) {
                Self::Inherit => None,
                inherited => inherited.limit(context),
            },
        }
    }
}

impl RawEffect {
    /// Runs every effect, succeeding with their values (`Vec<RawValue>`) in input order.
    ///
    /// Sequentially, the effects run in order on the running fiber and the first failure stops
    /// the rest. Concurrently, each runs on a child fiber; the first failure interrupts the
    /// others, and the result fails with the causes of every effect that failed other than by
    /// that interruption.
    #[must_use]
    pub fn all(effects: Vec<RawEffect>, concurrency: Concurrency) -> Self {
        let effects: Arc<[RawEffect]> = effects.into();
        Self::with_fiber(move |current| match concurrency.limit(&current.context()) {
            Some(1) => sequential(Arc::clone(&effects), 0, Arc::default()),
            limit => supervise(Arc::clone(&effects), limit.unwrap_or(usize::MAX), Goal::All),
        })
    }

    /// Runs every effect concurrently and succeeds with the first success, interrupting the rest;
    /// fails with every cause when none succeeds.
    #[must_use]
    pub fn race_all(effects: Vec<RawEffect>) -> Self {
        let effects: Arc<[RawEffect]> = effects.into();
        Self::suspend(move || supervise(Arc::clone(&effects), usize::MAX, Goal::FirstSuccess))
    }

    /// Runs every effect concurrently and ends with the first to finish, success or failure,
    /// interrupting the rest.
    #[must_use]
    pub fn race_first(effects: Vec<RawEffect>) -> Self {
        let effects: Arc<[RawEffect]> = effects.into();
        Self::suspend(move || supervise(Arc::clone(&effects), usize::MAX, Goal::FirstExit))
    }
}

fn sequential(
    effects: Arc<[RawEffect]>,
    index: usize,
    results: Arc<Mutex<Vec<RawValue>>>,
) -> RawEffect {
    let Some(effect) = effects.get(index).cloned() else {
        let values = mem::take(&mut *lock(&results));
        return RawEffect::once(RawExit::Success(RawValue::owned(values)));
    };
    effect.flat_map(move |value| {
        lock(&results).push(value);
        sequential(Arc::clone(&effects), index + 1, Arc::clone(&results))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Goal {
    All,
    FirstSuccess,
    FirstExit,
}

/// Child fibers started for one combinator run, so interruption can stop them all.
struct Group {
    parent: Arc<RawFiber>,
    context: RawContext,
    members: Mutex<Vec<Arc<RawFiber>>>,
    finished: UnboundedSender<(usize, Arc<RawFiber>)>,
}

impl Group {
    fn start(&self, index: usize, effect: RawEffect) {
        let child = spawn(effect, self.context.clone(), Some(&self.parent), true, false);
        lock(&self.members).push(Arc::clone(&child));
        let (finished, observed) = (self.finished.clone(), Arc::clone(&child));
        child.on_done(Box::new(move || {
            // The receiver outlives every member it waits for, so a send can only fail after the
            // run was abandoned, when no one needs the notice.
            drop(finished.send((index, observed)));
        }));
    }

    fn interrupt_all(&self) {
        for member in lock(&self.members).iter() {
            member.interrupt_fork(Some(self.parent.id()));
        }
    }

    fn stop_all(self: &Arc<Self>) -> RawEffect {
        let group = Arc::clone(self);
        RawEffect::async_with(move |_| {
            group.interrupt_all();
            let members = lock(&group.members).clone();
            AsyncStart::new(async move {
                for member in members {
                    member.wait().await;
                }
                RawExit::unit()
            })
        })
    }
}

fn supervise(effects: Arc<[RawEffect]>, limit: usize, goal: Goal) -> RawEffect {
    RawEffect::async_with(move |current| {
        let (finished, notices) = mpsc::unbounded_channel();
        let group = Arc::new(Group {
            parent: Arc::clone(current.fiber()),
            context: current.context(),
            members: Mutex::default(),
            finished,
        });
        let canceler = group.stop_all();
        AsyncStart::new(collect(Arc::clone(&effects), limit, goal, group, notices))
            .on_interrupt(canceler)
    })
}

struct Outcome {
    values: Vec<Option<RawValue>>,
    winner: Option<RawExit>,
    failure: Option<RawCause>,
}

impl Outcome {
    /// Adds `cause` to the failure; once siblings are being interrupted, causes that are only that
    /// interruption are dropped unless `keep_interruptions`.
    fn record_failure(&mut self, cause: RawCause, keep_interruptions: bool) {
        self.failure = match self.failure.take() {
            None => Some(cause),
            Some(known) if keep_interruptions || !cause.has_interrupts_only() => {
                Some(known.combine(cause))
            }
            Some(known) => Some(known),
        };
    }
}

async fn collect(
    effects: Arc<[RawEffect]>,
    limit: usize,
    goal: Goal,
    group: Arc<Group>,
    mut notices: UnboundedReceiver<(usize, Arc<RawFiber>)>,
) -> RawExit {
    let total = effects.len();
    let mut outcome =
        Outcome { values: (0..total).map(|_| None).collect(), winner: None, failure: None };
    let mut next = 0;
    let mut running = 0;
    let mut stopping = false;
    while next < total && running < limit {
        group.start(next, effects[next].clone());
        next += 1;
        running += 1;
    }
    while running > 0 {
        let Some((index, child)) = notices.recv().await else { break };
        running -= 1;
        let exit = child
            .take_exit()
            .unwrap_or_else(|| RawExit::die(Defect::new("a child's exit was taken")));
        let racing = outcome.winner.is_none() && !stopping;
        let decided = match exit {
            RawExit::Success(value) if goal == Goal::All => {
                outcome.values[index] = Some(value);
                false
            }
            RawExit::Failure(cause) if goal == Goal::All => {
                outcome.record_failure(cause, false);
                true
            }
            RawExit::Failure(cause) if goal == Goal::FirstSuccess => {
                outcome.record_failure(cause, racing);
                false
            }
            exit if racing => {
                outcome.winner = Some(exit);
                true
            }
            _ => false,
        };
        if decided && !stopping {
            stopping = true;
            group.interrupt_all();
        }
        if !stopping && next < total && running < limit {
            group.start(next, effects[next].clone());
            next += 1;
            running += 1;
        }
    }
    finish(goal, outcome)
}

fn finish(goal: Goal, outcome: Outcome) -> RawExit {
    if let Some(winner) = outcome.winner {
        return winner;
    }
    match (goal, outcome.failure) {
        (_, Some(cause)) => RawExit::Failure(cause),
        (Goal::All, None) => RawExit::Success(RawValue::owned(
            outcome.values.into_iter().flatten().collect::<Vec<_>>(),
        )),
        (_, None) => RawExit::die(Defect::new("a race needs at least one effect")),
    }
}
