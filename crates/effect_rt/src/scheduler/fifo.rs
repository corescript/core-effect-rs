use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::mem;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Wake, Waker};

use tokio::sync::Notify;

use crate::defect::Defect;
use crate::scheduler::Scheduler;
use crate::sync::{BoxFuture, catch, lock};

/// How many turns the driver takes before letting the rest of its Tokio runtime run, so timers,
/// I/O, and other tasks progress while fibers stay ready.
const TURNS_PER_TICK: u32 = 64;

// Where a task is between turns.
/// Parked: waiting for a wake-up.
const IDLE: u8 = 0;
/// In the ready queue.
const QUEUED: u8 = 1;
/// Being polled.
const RUNNING: u8 = 2;
/// Being polled, and woken meanwhile: it goes to the back of the queue once its turn ends.
const RUNNING_REQUEUED: u8 = 3;
/// Finished.
const DONE: u8 = 4;

struct State {
    ready: VecDeque<Arc<Task>>,
    /// Every unfinished task, owned here so a parked task lives until it finishes even when
    /// nothing keeps its waker, as Tokio keeps its tasks; a stopping driver drops their futures
    /// as Tokio does at shutdown.
    unfinished: HashMap<u64, Arc<Task>>,
    next_task: u64,
    /// Set once the driver is gone: nothing runs the queue any more.
    stopped: bool,
    /// Counts the times the driver found no task ready or running.
    idle_epoch: u64,
    /// The earliest turn count at which an idleness waiter gives up; `u64::MAX` when none does.
    deadline: u64,
    idle_waiters: Vec<Waker>,
}

struct Shared {
    state: Mutex<State>,
    /// Tasks queued or running.
    active: AtomicUsize,
    /// Turns taken so far.
    turns: AtomicU64,
    /// [`State::deadline`], read by the driver after every turn without locking.
    deadline: AtomicU64,
    wake_driver: Notify,
}

impl Shared {
    /// Queues a woken task at the back, unless the driver has stopped.
    fn schedule(&self, task: Arc<Task>) {
        let mut state = lock(&self.state);
        if state.stopped {
            return;
        }
        self.active.fetch_add(1, Ordering::SeqCst);
        state.ready.push_back(task);
        drop(state);
        self.wake_driver.notify_one();
    }

    fn pop(&self) -> Option<Arc<Task>> {
        lock(&self.state).ready.pop_front()
    }

    /// Polls `task` once, then parks it, requeues it at the back when it was woken meanwhile, or
    /// drops it once finished. A panicking task finishes.
    fn turn(&self, task: Arc<Task>) {
        task.state.store(RUNNING, Ordering::SeqCst);
        let waker = Waker::from(Arc::clone(&task));
        let mut future = lock(&task.future);
        let pending = future.as_mut().is_some_and(|future| {
            let polled = catch(|| future.as_mut().poll(&mut Context::from_waker(&waker)));
            matches!(polled, Ok(Poll::Pending))
        });
        let finished = if pending { None } else { future.take() };
        drop(future);
        let turns = self.turns.fetch_add(1, Ordering::SeqCst) + 1;
        if !pending {
            task.state.store(DONE, Ordering::SeqCst);
            self.active.fetch_sub(1, Ordering::SeqCst);
            lock(&self.state).unfinished.remove(&task.id);
            // Dropping the future may wake other tasks; this one is done and stays so.
            drop(finished);
        } else if task
            .state
            .compare_exchange(RUNNING, IDLE, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.active.fetch_sub(1, Ordering::SeqCst);
        } else {
            task.state.store(QUEUED, Ordering::SeqCst);
            lock(&self.state).ready.push_back(task);
        }
        if turns >= self.deadline.load(Ordering::SeqCst) {
            self.wake_idle_waiters(|state| turns >= state.deadline);
        }
    }

    /// When no task is ready, records that the scheduler is idle and wakes every idleness
    /// waiter, deciding both under one lock so no task can be spawned or woken in between;
    /// returns whether it was idle. Only the driver calls it, between turns, so no task is
    /// running then.
    fn settle(&self) -> bool {
        let waiters = {
            let mut state = lock(&self.state);
            if !state.ready.is_empty() {
                return false;
            }
            state.idle_epoch += 1;
            self.take_idle_waiters(&mut state)
        };
        wake_all(waiters);
        true
    }

    /// Wakes every idleness waiter when `due` says so; the waiters still waiting register again.
    fn wake_idle_waiters(&self, due: impl FnOnce(&mut State) -> bool) {
        let waiters = {
            let mut state = lock(&self.state);
            if !due(&mut state) {
                return;
            }
            self.take_idle_waiters(&mut state)
        };
        wake_all(waiters);
    }

    fn take_idle_waiters(&self, state: &mut State) -> Vec<Waker> {
        state.deadline = u64::MAX;
        self.deadline.store(u64::MAX, Ordering::SeqCst);
        mem::take(&mut state.idle_waiters)
    }
}

fn wake_all(waiters: Vec<Waker>) {
    for waiter in waiters {
        waiter.wake();
    }
}

/// A fiber task and where it is between turns.
struct Task {
    id: u64,
    state: AtomicU8,
    future: Mutex<Option<BoxFuture<()>>>,
    /// Weak, since the scheduler owns its unfinished tasks.
    shared: Weak<Shared>,
}

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let mut current = self.state.load(Ordering::SeqCst);
        loop {
            let next = match current {
                IDLE => QUEUED,
                RUNNING => RUNNING_REQUEUED,
                _ => return,
            };
            match self.state.compare_exchange_weak(
                current,
                next,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => {
                    if next == QUEUED
                        && let Some(shared) = self.shared.upgrade()
                    {
                        shared.schedule(Arc::clone(self));
                    }
                    return;
                }
                Err(actual) => current = actual,
            }
        }
    }
}

/// A scheduler that runs fibers strictly in the order they become ready, one turn at a time.
///
/// Every spawned task, and every task woken while parked, goes to the back of one ready queue; a
/// task woken during its own turn goes to the back once the turn ends. A single [`FifoDriver`]
/// polls the front task, one poll per turn, so the order in which fibers run is the order in
/// which they became ready — the order of JavaScript's job queue — however the Tokio runtime
/// hosting the driver orders its own tasks. Yielding ([`Scheduler::yield_now`]) puts the fiber
/// behind every fiber ready at that moment. As Tokio does with its tasks, the scheduler keeps
/// every task until it finishes or the driver stops, even a parked task nothing will wake.
///
/// [`FifoScheduler::new`] returns the scheduler and its driver; fibers run only while the
/// driver's [`drive`](FifoDriver::drive) future is polled, typically spawned on a
/// `current_thread` Tokio runtime or a `LocalSet`. Install the scheduler as the
/// [`references::SCHEDULER`](crate::references::SCHEDULER) reference so fibers fork onto it.
///
/// ```
/// use std::sync::Arc;
///
/// use effect_rt::{Context, Effect, Exit, FifoScheduler, Scheduler, Value, references};
///
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let (scheduler, driver) = FifoScheduler::new();
/// tokio::spawn(driver.drive());
///
/// let on_fifo: Arc<dyn Scheduler> = Arc::new(scheduler.clone());
/// let context = Context::empty().insert(references::SCHEDULER, Arc::new(on_fifo));
/// let effect = Effect::yield_now().zip_right(Effect::from_fn(|| Exit::Success(Value::owned(7))));
/// let exit = effect_rt::run(effect, context).await;
/// assert!(matches!(exit, Exit::Success(value) if value.downcast_ref::<i32>() == Some(&7)));
/// # });
/// ```
#[derive(Clone)]
pub struct FifoScheduler {
    shared: Arc<Shared>,
}

/// The single task that runs a [`FifoScheduler`]'s fibers; see [`FifoDriver::drive`].
#[must_use = "a FIFO scheduler runs nothing until its driver is driven"]
pub struct FifoDriver {
    shared: Arc<Shared>,
}

impl FifoScheduler {
    /// A scheduler with no tasks, and the driver that runs them.
    pub fn new() -> (Self, FifoDriver) {
        let state = State {
            ready: VecDeque::new(),
            unfinished: HashMap::new(),
            next_task: 0,
            stopped: false,
            idle_epoch: 0,
            deadline: u64::MAX,
            idle_waiters: Vec::new(),
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            active: AtomicUsize::new(0),
            turns: AtomicU64::new(0),
            deadline: AtomicU64::new(u64::MAX),
            wake_driver: Notify::new(),
        });
        (Self { shared: Arc::clone(&shared) }, FifoDriver { shared })
    }

    /// How many tasks are queued or running: started or woken and not yet parked or finished;
    /// none once the driver has stopped.
    #[must_use]
    pub fn active_tasks(&self) -> usize {
        self.shared.active.load(Ordering::SeqCst)
    }

    /// Waits until the scheduler is quiescent: until the driver next finds no task ready or
    /// running, so every task other than one waiting here has parked or finished.
    ///
    /// A caller outside the scheduler's tasks completes at once when no task is ready or running.
    /// A task of this scheduler waiting here parks, and resumes in the turn after the others park.
    /// Once the driver has stopped, the scheduler is quiescent for good.
    ///
    /// The future completes with [`NeverIdle`] when the driver has taken `max_turns` turns
    /// without becoming quiescent, as when a task yields in an endless loop.
    pub fn until_idle(&self, max_turns: u64) -> UntilIdle {
        UntilIdle { shared: Arc::clone(&self.shared), max_turns, started: None }
    }
}

impl Scheduler for FifoScheduler {
    /// Queues `task` behind every ready task.
    ///
    /// # Errors
    ///
    /// Returns a defect once the driver has stopped.
    fn spawn(&self, task: BoxFuture<()>) -> Result<(), Defect> {
        let mut state = lock(&self.shared.state);
        if state.stopped {
            drop(state);
            return Err(Defect::new("the FIFO scheduler's driver has stopped"));
        }
        let id = state.next_task;
        state.next_task += 1;
        let task = Arc::new(Task {
            id,
            state: AtomicU8::new(QUEUED),
            future: Mutex::new(Some(task)),
            shared: Arc::downgrade(&self.shared),
        });
        state.unfinished.insert(id, Arc::clone(&task));
        self.shared.active.fetch_add(1, Ordering::SeqCst);
        state.ready.push_back(task);
        drop(state);
        self.shared.wake_driver.notify_one();
        Ok(())
    }

    /// Requeues the calling task behind every task ready now.
    fn yield_now(&self) -> BoxFuture<()> {
        Box::pin(YieldOnce { yielded: false })
    }
}

impl FifoDriver {
    /// Runs the scheduler's tasks, one turn at a time from the front of the ready queue, waiting
    /// while none is ready.
    ///
    /// The future never completes; poll it on one Tokio task for as long as the scheduler's
    /// fibers should run. Every so many turns it lets the rest of its runtime run, so timers and
    /// I/O progress while fibers stay ready. Dropping it stops the scheduler: every unfinished
    /// task is dropped, as Tokio drops its tasks at shutdown, wake-ups queue nothing, and
    /// spawning fails.
    pub async fn drive(self) {
        let shared = &self.shared;
        let mut budget = TURNS_PER_TICK;
        loop {
            if let Some(task) = shared.pop() {
                shared.turn(task);
                budget -= 1;
                if budget == 0 {
                    budget = TURNS_PER_TICK;
                    tokio::task::yield_now().await;
                }
                continue;
            }
            let mut woken = pin!(shared.wake_driver.notified());
            woken.as_mut().enable();
            if !shared.settle() {
                continue;
            }
            woken.await;
            budget = TURNS_PER_TICK;
        }
    }
}

impl Drop for FifoDriver {
    fn drop(&mut self) {
        let (queued, unfinished) = {
            let mut state = lock(&self.shared.state);
            state.stopped = true;
            // Tasks are counted only under this lock while the driver runs, so none counts again.
            self.shared.active.store(0, Ordering::SeqCst);
            (mem::take(&mut state.ready), mem::take(&mut state.unfinished))
        };
        for task in unfinished.into_values() {
            task.state.store(DONE, Ordering::SeqCst);
            let future = lock(&task.future).take();
            drop(future);
        }
        drop(queued);
        // Nothing runs any more, so waiters for quiescence need not wait.
        self.shared.wake_idle_waiters(|_| true);
    }
}

/// Waits until a [`FifoScheduler`] is quiescent; see [`FifoScheduler::until_idle`].
#[must_use = "futures do nothing unless polled"]
pub struct UntilIdle {
    shared: Arc<Shared>,
    max_turns: u64,
    /// The idle epoch when waiting began, and the turn count at which to give up.
    started: Option<(u64, u64)>,
}

impl Future for UntilIdle {
    type Output = Result<(), NeverIdle>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let shared = Arc::clone(&self.shared);
        let mut state = lock(&shared.state);
        if state.stopped {
            return Poll::Ready(Ok(()));
        }
        let (epoch, give_up_at) = match self.started {
            Some(started) => started,
            None if shared.active.load(Ordering::SeqCst) == 0 => return Poll::Ready(Ok(())),
            None => {
                let turns = shared.turns.load(Ordering::SeqCst);
                let started = (state.idle_epoch, turns.saturating_add(self.max_turns));
                self.started = Some(started);
                started
            }
        };
        if state.idle_epoch != epoch {
            return Poll::Ready(Ok(()));
        }
        if shared.turns.load(Ordering::SeqCst) >= give_up_at {
            return Poll::Ready(Err(NeverIdle { turns: self.max_turns }));
        }
        if give_up_at < state.deadline {
            state.deadline = give_up_at;
            shared.deadline.store(give_up_at, Ordering::SeqCst);
        }
        if !state.idle_waiters.iter().any(|waiter| waiter.will_wake(cx.waker())) {
            state.idle_waiters.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

/// The error of [`FifoScheduler::until_idle`] when the scheduler stays busy for its whole turn
/// budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NeverIdle {
    turns: u64,
}

impl NeverIdle {
    /// The turn budget that ran out.
    #[must_use]
    pub const fn turns(&self) -> u64 {
        self.turns
    }
}

impl fmt::Display for NeverIdle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the scheduler took {} turns without every task parking", self.turns)
    }
}

impl Error for NeverIdle {}

/// Wakes its task at once and stays pending for one poll, so the task goes behind every task
/// ready now.
struct YieldOnce {
    yielded: bool,
}

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.yielded {
            return Poll::Ready(());
        }
        self.yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

impl fmt::Debug for FifoScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.shared.state);
        f.debug_struct("FifoScheduler")
            .field("ready", &state.ready.len())
            .field("active", &self.active_tasks())
            .field("stopped", &state.stopped)
            .finish()
    }
}

impl fmt::Debug for FifoDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FifoDriver").finish_non_exhaustive()
    }
}

impl fmt::Debug for UntilIdle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UntilIdle").field("max_turns", &self.max_turns).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};
    use std::task::{Context, Poll, Waker};
    use std::thread;

    use super::FifoScheduler;
    use crate::scheduler::Scheduler;
    use crate::sync::lock;

    type Log = Arc<Mutex<Vec<&'static str>>>;

    fn record(log: &Log, entry: &'static str) {
        lock(log).push(entry);
    }

    /// Runs `turns` turns of `scheduler`'s driver on this thread.
    fn take_turns(scheduler: &FifoScheduler, turns: usize) {
        for _ in 0..turns {
            let task = scheduler.shared.pop().expect("a task is ready");
            scheduler.shared.turn(task);
        }
    }

    #[test]
    fn a_task_woken_from_another_thread_during_its_turn_runs_again_after_the_ready_ones() {
        let (scheduler, _driver) = FifoScheduler::new();
        let log = Log::default();
        let (polls, first_log) = (Arc::new(Mutex::new(0)), Arc::clone(&log));
        let woken_elsewhere = std::future::poll_fn(move |cx: &mut Context<'_>| {
            let mut polls = lock(&polls);
            *polls += 1;
            if *polls > 1 {
                record(&first_log, "woken task resumes");
                return Poll::Ready(());
            }
            record(&first_log, "woken task runs");
            // Another thread wakes the task while its turn is still in progress.
            let (sent, done) = mpsc::channel();
            let waker: Waker = cx.waker().clone();
            thread::spawn(move || {
                waker.wake();
                sent.send(()).expect("the turn is waiting for the wake-up");
            });
            done.recv().expect("the waking thread finishes");
            Poll::Pending
        });
        let second_log = Arc::clone(&log);
        let ready = std::future::poll_fn(move |_: &mut Context<'_>| {
            record(&second_log, "ready task runs");
            Poll::Ready(())
        });
        assert!(scheduler.spawn(Box::pin(woken_elsewhere)).is_ok());
        assert!(scheduler.spawn(Box::pin(ready)).is_ok());

        take_turns(&scheduler, 3);
        assert_eq!(*lock(&log), vec!["woken task runs", "ready task runs", "woken task resumes"]);
        assert_eq!(scheduler.active_tasks(), 0);
    }

    #[test]
    fn a_task_woken_after_its_turn_joins_the_back_of_the_queue() {
        let (scheduler, _driver) = FifoScheduler::new();
        let parked: Arc<Mutex<Option<Waker>>> = Arc::default();
        let keeping = Arc::clone(&parked);
        let mut polls = 0;
        let parks = std::future::poll_fn(move |cx: &mut Context<'_>| {
            polls += 1;
            if polls > 1 {
                return Poll::Ready(());
            }
            *lock(&keeping) = Some(cx.waker().clone());
            Poll::Pending
        });
        assert!(scheduler.spawn(Box::pin(parks)).is_ok());
        take_turns(&scheduler, 1);
        assert_eq!(scheduler.active_tasks(), 0);

        let waker = lock(&parked).take().expect("the task parked");
        waker.wake_by_ref();
        waker.wake();
        assert_eq!(scheduler.active_tasks(), 1);
        take_turns(&scheduler, 1);
        assert_eq!(scheduler.active_tasks(), 0);
        assert!(scheduler.shared.pop().is_none());
    }
}
