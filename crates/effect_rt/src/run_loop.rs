//! The fiber run loop: an iterative trampoline over an explicit continuation stack.
//!
//! Pure steps run without suspending the Tokio task and without growing the call stack. Only
//! asynchronous operations and periodic yields await.

use std::sync::Arc;
use std::task::{Context as TaskContext, Poll, Waker};

use crate::cause::{Cause, Reason};
use crate::context::Context;
use crate::defect::{AsyncInRunSyncDefect, Defect, RawAwaitInsideEffectGenDefect};
use crate::effect::{AsyncStart, Effect, ExitFn, FailureFn, MapFn, Op, SuccessFn};
use crate::exit::Exit;
use crate::fiber::{CurrentFiber, Fiber};
use crate::generator::{GenSlot, Yielded};
use crate::references;
use crate::sync::{BoxFuture, CatchUnwind, catch};
use crate::value::Value;

/// Whether the loop may suspend its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Async,
    Sync,
}

enum Frame {
    OnSuccess(SuccessFn),
    Map(MapFn),
    Fold { on_failure: Option<FailureFn>, on_success: Option<SuccessFn> },
    RestoreInterruptible(bool),
    RestoreContext(Context),
    Finalize(ExitFn),
    AfterFinalizer(Exit),
    Generator(Box<GeneratorRun>),
    Span(Arc<str>),
}

struct GeneratorRun {
    future: BoxFuture<Exit>,
    slot: GenSlot,
}

enum Step {
    Eval(Effect),
    Done(Exit),
}

impl Step {
    fn from_built(effect: Result<Effect, Defect>) -> Self {
        effect.map_or_else(|defect| Self::Done(Exit::die(defect)), Self::Eval)
    }
}

enum Next {
    Step(Step),
    Await(AsyncStart),
    Yield,
}

pub(crate) struct RunLoop {
    fiber: Arc<Fiber>,
    stack: Vec<Frame>,
    interruptible: bool,
    mode: Mode,
    ops: usize,
    max_ops: usize,
}

impl RunLoop {
    pub(crate) fn new(fiber: Arc<Fiber>, interruptible: bool, mode: Mode) -> Self {
        let max_ops = references::max_ops_before_yield(&fiber.context());
        Self { fiber, stack: Vec::new(), interruptible, mode, ops: 0, max_ops }
    }

    /// Runs `effect` to its exit, then interrupts and awaits the fiber's remaining children.
    pub(crate) async fn run(mut self, effect: Effect) -> Exit {
        let exit = self.evaluate(effect).await;
        self.supervise_children().await;
        exit
    }

    async fn evaluate(&mut self, effect: Effect) -> Exit {
        let mut step = Step::Eval(effect);
        loop {
            step = match step {
                Step::Done(exit) => match self.stack.pop() {
                    None => return exit,
                    Some(frame) => self.resume(frame, exit),
                },
                Step::Eval(effect) => {
                    self.ops += 1;
                    if self.ops >= self.max_ops {
                        self.ops = 0;
                        self.max_ops = references::max_ops_before_yield(&self.fiber.context());
                        self.yield_now().await;
                    }
                    match self.eval(&effect) {
                        Next::Step(step) => step,
                        Next::Await(start) => self.await_async(start).await,
                        Next::Yield => {
                            self.yield_now().await;
                            Step::Done(Exit::unit())
                        }
                    }
                }
            };
        }
    }

    fn interrupted_while_interruptible(&self) -> bool {
        self.interruptible && self.fiber.is_interrupt_requested()
    }

    /// The cause that passes a recovery interruption skips. The failures the recovery would have
    /// handled cannot reach code expecting what it produces, so they give way to the
    /// interruption, which is what ends the fiber; defects stay.
    fn skip_recovery(&self, cause: Cause) -> Cause {
        let (reasons, annotations) = cause.into_parts();
        let kept =
            reasons.into_iter().filter(|reason| !matches!(reason, Reason::Fail(_))).collect();
        let cause = Cause::from_parts(kept, annotations);
        if cause.has_interruption() { cause } else { cause.combine(self.fiber.interrupt_cause()) }
    }

    fn interruption(&self) -> Step {
        Step::Done(Exit::Failure(self.fiber.interrupt_cause()))
    }

    // Steps that run user code or wait first honor a pending interruption; steps that only push
    // continuations do not, so a finalizer reached is a finalizer that runs.
    fn eval(&mut self, effect: &Effect) -> Next {
        let current = CurrentFiber { fiber: &self.fiber, interruptible: self.interruptible };
        let step = match &*effect.0 {
            Op::Sync(_)
            | Op::Once(_)
            | Op::WithFiber(_)
            | Op::Async(_)
            | Op::Gen(_)
            | Op::YieldNow
                if self.interrupted_while_interruptible() =>
            {
                self.interruption()
            }
            Op::Sync(f) => Step::Done(catch(|| f()).unwrap_or_else(Exit::die)),
            Op::Once(cell) => Step::Done(Effect::take_once(cell)),
            Op::WithFiber(f) => Step::from_built(catch(|| f(&current))),
            Op::Async(f) => {
                return match catch(|| f(&current)) {
                    Ok(start) => Next::Await(start),
                    Err(defect) => Next::Step(Step::Done(Exit::die(defect))),
                };
            }
            Op::Gen(f) => {
                let slot = GenSlot::default();
                match catch(|| f(slot.clone())) {
                    Ok(future) => self.poll_generator(GeneratorRun { future, slot }),
                    Err(defect) => Step::Done(Exit::die(defect)),
                }
            }
            Op::YieldNow => return Next::Yield,
            Op::FlatMap(effect, next) => self.push(Frame::OnSuccess(Arc::clone(next)), effect),
            Op::Map(effect, f) => self.push(Frame::Map(Arc::clone(f)), effect),
            Op::Fold { effect, on_failure, on_success } => self.push(
                Frame::Fold { on_failure: on_failure.clone(), on_success: on_success.clone() },
                effect,
            ),
            Op::SetInterruptible(effect, interruptible) => {
                self.stack.push(Frame::RestoreInterruptible(self.interruptible));
                self.interruptible = *interruptible;
                Step::Eval(effect.clone())
            }
            Op::Locally(effect, f) => {
                let previous = self.fiber.context();
                match catch(|| f(&previous)) {
                    Ok(next) => {
                        self.fiber.set_context(next);
                        self.push(Frame::RestoreContext(previous), effect)
                    }
                    Err(defect) => Step::Done(Exit::die(defect)),
                }
            }
            Op::OnExit(effect, finalizer) => {
                self.stack.push(Frame::RestoreInterruptible(self.interruptible));
                self.push(Frame::Finalize(Arc::clone(finalizer)), effect)
            }
            Op::Span(effect, name) => self.push(Frame::Span(Arc::clone(name)), effect),
        };
        Next::Step(step)
    }

    fn push(&mut self, frame: Frame, effect: &Effect) -> Step {
        self.stack.push(frame);
        Step::Eval(effect.clone())
    }

    fn resume(&mut self, frame: Frame, exit: Exit) -> Step {
        match exit {
            Exit::Success(value) => self.resume_success(frame, value),
            Exit::Failure(cause) => self.resume_failure(frame, cause),
        }
    }

    fn resume_success(&mut self, frame: Frame, value: Value) -> Step {
        match frame {
            Frame::OnSuccess(next) | Frame::Fold { on_success: Some(next), .. } => {
                Step::from_built(catch(|| next(value)))
            }
            Frame::Map(f) => Step::Done(catch(|| f(value)).map_or_else(Exit::die, Exit::Success)),
            Frame::RestoreInterruptible(previous) => {
                self.interruptible = previous;
                if self.interrupted_while_interruptible() {
                    self.interruption()
                } else {
                    Step::Done(Exit::Success(value))
                }
            }
            Frame::RestoreContext(previous) => {
                self.fiber.set_context(previous);
                Step::Done(Exit::Success(value))
            }
            Frame::Finalize(finalizer) => self.finalize(&finalizer, Exit::Success(value)),
            Frame::AfterFinalizer(original) => Step::Done(original),
            Frame::Generator(run) => {
                run.slot.resume(value);
                self.poll_generator(*run)
            }
            Frame::Fold { on_success: None, .. } | Frame::Span(_) => {
                Step::Done(Exit::Success(value))
            }
        }
    }

    fn resume_failure(&mut self, frame: Frame, cause: Cause) -> Step {
        match frame {
            Frame::Fold { on_failure: Some(handler), .. } => {
                if self.interrupted_while_interruptible() {
                    Step::Done(Exit::Failure(self.skip_recovery(cause)))
                } else {
                    Step::from_built(catch(|| handler(cause)))
                }
            }
            Frame::RestoreInterruptible(previous) => {
                self.interruptible = previous;
                Step::Done(Exit::Failure(cause))
            }
            Frame::RestoreContext(previous) => {
                self.fiber.set_context(previous);
                Step::Done(Exit::Failure(cause))
            }
            Frame::Finalize(finalizer) => self.finalize(&finalizer, Exit::Failure(cause)),
            Frame::AfterFinalizer(original) => Step::Done(match original {
                Exit::Success(_) => Exit::Failure(cause),
                Exit::Failure(original) => Exit::Failure(original.combine(cause)),
            }),
            Frame::Span(name) => Step::Done(Exit::Failure(cause.with_span(name))),
            Frame::OnSuccess(_) | Frame::Map(_) | Frame::Generator(_) | Frame::Fold { .. } => {
                Step::Done(Exit::Failure(cause))
            }
        }
    }

    // The `RestoreInterruptible` frame beneath every `Finalize` frame restores the region's
    // interruptibility once the finalizer has run.
    fn finalize(&mut self, finalizer: &ExitFn, exit: Exit) -> Step {
        self.interruptible = false;
        match catch(|| finalizer(&exit)) {
            Ok(effect) => {
                self.stack.push(Frame::AfterFinalizer(exit));
                Step::Eval(effect)
            }
            Err(defect) => Step::Done(match exit {
                Exit::Success(_) => Exit::die(defect),
                Exit::Failure(cause) => Exit::Failure(cause.combine(Cause::die(defect))),
            }),
        }
    }

    fn poll_generator(&mut self, mut run: GeneratorRun) -> Step {
        let mut cx = TaskContext::from_waker(Waker::noop());
        match catch(|| run.future.as_mut().poll(&mut cx)) {
            Err(defect) => Step::Done(Exit::die(defect)),
            Ok(Poll::Ready(exit)) => Step::Done(exit),
            Ok(Poll::Pending) => match run.slot.take_yielded() {
                Yielded::Effect(effect) => {
                    self.stack.push(Frame::Generator(Box::new(run)));
                    Step::Eval(effect)
                }
                Yielded::Nothing => {
                    Step::Done(Exit::die(Defect::with_payload(RawAwaitInsideEffectGenDefect)))
                }
                Yielded::Overlapping => Step::Done(Exit::die(Defect::new(
                    "a generator yielded several effects at once; await each yield before starting the next",
                ))),
            },
        }
    }

    async fn await_async(&mut self, start: AsyncStart) -> Step {
        if self.mode == Mode::Sync {
            return Step::Done(Exit::die(Defect::with_payload(AsyncInRunSyncDefect)));
        }
        let AsyncStart { future, on_interrupt } = start;
        let future = CatchUnwind::new(future);
        if !self.interruptible {
            return Step::Done(future.await);
        }
        let fiber = Arc::clone(&self.fiber);
        tokio::select! {
            biased;
            () = fiber.interrupt_requested() => match on_interrupt {
                None => self.interruption(),
                Some(canceler) => {
                    self.stack.push(Frame::RestoreInterruptible(true));
                    self.interruptible = false;
                    Step::Eval(canceler.catch_cause(|_| Effect::unit()))
                }
            },
            exit = future => Step::Done(exit),
        }
    }

    // Not an `async fn`: holding `&self` across the await would require the loop to be `Sync`.
    fn yield_now(&self) -> impl Future<Output = ()> + Send + 'static {
        let yielding = (self.mode == Mode::Async)
            .then(|| references::scheduler(&self.fiber.context()).yield_now());
        async move {
            if let Some(yielding) = yielding {
                yielding.await;
            }
        }
    }

    async fn supervise_children(&mut self) {
        self.interruptible = false;
        let children = self.fiber.take_children();
        for child in &children {
            child.interrupt_fork(Some(self.fiber.id()));
        }
        if self.mode == Mode::Async {
            for child in children {
                child.wait().await;
            }
        }
    }
}
