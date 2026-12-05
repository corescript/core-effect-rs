use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::pin::{Pin, pin};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context as TaskContext, Poll};
use std::thread::{self, JoinHandle, ThreadId};

use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Notify, watch};
use tokio::task::LocalSet;

use crate::context::Context;
use crate::defect::Defect;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::{Fiber, current_fiber_id};
use crate::fiber_id::FiberId;
use crate::fork::spawn;
use crate::references;
use crate::runtime::Awaiting;
use crate::scheduler::{FifoDriver, FifoScheduler, Scheduler};
use crate::sync::lock;

/// The context key under which a worker's fibers, and every fiber they fork however they fork
/// it, find the worker's [`Tracker`].
const TRACKER: &str = "effect/rt/WorkerFibers";

/// Where a worker is in its life, which decides the fibers it admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Admits every fiber.
    Open,
    /// Stopping: admits only fibers that the worker's own fibers start as they finish, such as
    /// children forked by finalizers, and interrupts them at once.
    Draining,
    /// Stopped: every fiber has finished, and none is admitted.
    Closed,
}

struct Fibers {
    running: HashMap<FiberId, Arc<Fiber>>,
    phase: Phase,
}

/// Every unfinished fiber of a worker, and whether the worker admits new ones, so stopping the
/// worker can interrupt them all and wait for their finalizers.
pub(crate) struct Tracker {
    label: String,
    fibers: Mutex<Fibers>,
    /// Woken when the last running fiber finishes.
    settled: Notify,
}

impl Tracker {
    fn new(label: String) -> Self {
        let fibers = Fibers { running: HashMap::new(), phase: Phase::Open };
        Self { label, fibers: Mutex::new(fibers), settled: Notify::new() }
    }

    /// The tracker of the worker `context` belongs to, if any.
    pub(crate) fn of(context: &Context) -> Option<Arc<Self>> {
        context.get_as::<Self>(TRACKER)
    }

    /// Admits `fiber`, about to start with this worker's context, and tracks it until it
    /// finishes.
    ///
    /// # Errors
    ///
    /// Returns a defect, tracking nothing, once the worker is stopping, unless a fiber the worker
    /// still tracks starts `fiber`, as a finalizer forking a fiber does while the worker drains;
    /// such a fiber is admitted and interrupted at once.
    pub(crate) fn admit(self: &Arc<Self>, fiber: &Arc<Fiber>) -> Result<(), Defect> {
        let draining = {
            let mut fibers = lock(&self.fibers);
            let draining = match fibers.phase {
                Phase::Open => false,
                Phase::Draining
                    if current_fiber_id().is_some_and(|by| fibers.running.contains_key(&by)) =>
                {
                    true
                }
                Phase::Draining | Phase::Closed => {
                    return Err(Defect::new(format!("the worker `{}` has shut down", self.label)));
                }
            };
            fibers.running.insert(fiber.id(), Arc::clone(fiber));
            draining
        };
        if draining {
            fiber.interrupt_fork(None);
        }
        let (tracker, id) = (Arc::downgrade(self), fiber.id());
        fiber.on_done(Box::new(move || {
            if let Some(tracker) = Weak::upgrade(&tracker) {
                tracker.finished(id);
            }
        }));
        Ok(())
    }

    fn finished(&self, id: FiberId) {
        let settled = {
            let mut fibers = lock(&self.fibers);
            fibers.running.remove(&id);
            fibers.running.is_empty()
        };
        if settled {
            self.settled.notify_waiters();
        }
    }

    fn is_open(&self) -> bool {
        lock(&self.fibers).phase == Phase::Open
    }

    /// Stops admitting work from outside, at once, whatever the worker thread is doing.
    fn close_admission(&self) {
        let mut fibers = lock(&self.fibers);
        if fibers.phase == Phase::Open {
            fibers.phase = Phase::Draining;
        }
    }

    /// Interrupts every fiber, including those admitted while they drain, and waits until all
    /// have finished; then admits nothing more. Admission closed when the stop was requested.
    async fn stop(&self) {
        let running: Vec<Arc<Fiber>> = lock(&self.fibers).running.values().cloned().collect();
        for fiber in running {
            fiber.interrupt_fork(None);
        }
        loop {
            let mut settled = pin!(self.settled.notified());
            settled.as_mut().enable();
            {
                // Closing under the lock that finds no fiber running, so none can slip in after.
                let mut fibers = lock(&self.fibers);
                if fibers.running.is_empty() {
                    fibers.phase = Phase::Closed;
                    return;
                }
            }
            settled.await;
        }
    }
}

/// The worker thread's join, shared by every shutdown so that each waits for the same exit.
///
/// The thread stays here until a join actually starts: each waiting shutdown queues an attempt
/// on its own blocking pool, the first attempt to run takes the thread and joins it, and later
/// ones find nothing left to do, so no caller's busy pool holds back another caller.
struct ThreadJoin {
    /// The worker thread, until a join starts.
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Whether the thread has been joined. An attempt dropped before it ran notifies too, so
    /// waiting shutdowns try again.
    joined: watch::Sender<bool>,
}

impl ThreadJoin {
    /// Joins the worker thread on the calling thread, unless a join has started already.
    fn join(&self) {
        let Some(thread) = lock(&self.thread).take() else {
            return;
        };
        // A worker thread runs no user code outside fibers, which catch panics, so its result
        // says nothing a caller could act on.
        drop(thread.join());
        self.joined.send_replace(true);
    }

    /// Has the worker thread joined, unless a join has started already: on the blocking pool of
    /// the Tokio runtime running the caller, or on the caller's thread when no runtime runs it
    /// or its runtime no longer runs blocking work.
    fn attempt(self: &Arc<Self>) {
        if lock(&self.thread).is_none() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.join();
            return;
        };
        let attempt = Attempt { join: Arc::clone(self), ran: false };
        let queued = runtime.spawn_blocking(move || attempt.run());
        // A runtime shutting down finishes the attempt at once, without running it.
        if queued.is_finished() {
            self.join();
        }
    }
}

/// A join attempt queued on a blocking pool; dropped before it ran, it wakes the waiting
/// shutdowns so they can try again.
struct Attempt {
    join: Arc<ThreadJoin>,
    ran: bool,
}

impl Attempt {
    fn run(mut self) {
        self.ran = true;
        self.join.join();
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if !self.ran {
            self.join.joined.send_modify(|_| {});
        }
    }
}

/// What a worker's handles and its thread share.
struct Shared {
    /// The worker's scheduler, as the `effect/Scheduler` reference stores it.
    scheduler: Arc<dyn Any + Send + Sync>,
    tracker: Arc<Tracker>,
    stop: watch::Sender<bool>,
}

impl Shared {
    /// Closes admission at once, then has the worker thread interrupt and drain its fibers.
    fn request_stop(&self) {
        self.tracker.close_admission();
        self.stop.send_replace(true);
    }

    /// Drives the worker's fibers until a stop is requested and every one of them has finished.
    async fn serve(self: Arc<Self>, driver: FifoDriver) {
        let driving = driver.drive();
        tokio::select! {
            biased;
            () = driving => {}
            () = self.stop_gracefully() => {}
        }
    }

    async fn stop_gracefully(&self) {
        let mut stop = self.stop.subscribe();
        drop(stop.wait_for(|stop| *stop).await);
        self.tracker.stop().await;
    }

    /// `context` with the worker's scheduler and fiber tracking.
    fn on_worker(&self, context: Context) -> Context {
        let tracker: Arc<dyn Any + Send + Sync> = Arc::clone(&self.tracker) as _;
        context.insert(references::SCHEDULER, Arc::clone(&self.scheduler)).insert(TRACKER, tracker)
    }
}

/// The handles' share of a worker: stopping it once the last handle is gone.
struct Handle {
    shared: Arc<Shared>,
    /// The worker thread, on which a shutdown only requests the stop.
    thread_id: ThreadId,
    /// Closes when the worker thread has finished its work.
    finished: watch::Receiver<()>,
    join: Arc<ThreadJoin>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shared.request_stop();
    }
}

/// A runtime that shuts down without blocking when dropped unused, as it is when its thread
/// cannot start, even inside an asynchronous context.
struct Unstarted(Option<Runtime>);

impl Drop for Unstarted {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// An isolated, single-threaded place to run effects in deterministic FIFO order: the Tokio
/// counterpart of an actor.
///
/// Each worker owns an OS thread, named after its label, running a `current_thread` Tokio runtime
/// and a [`LocalSet`] whose only job is to drive a [`FifoScheduler`].
/// Effects run there, and so do the fibers they fork, taking their turns strictly in the order
/// they become ready; timers and I/O they await use the worker's runtime, and the futures they
/// await may start `!Send` work on the worker's thread with [`tokio::task::spawn_local`]. Clones
/// share the worker.
///
/// Dropping a [`WorkerRunFuture`] interrupts its fiber without ever aborting the thread, so its
/// finalizers and uninterruptible regions still finish there. [`Worker::shutdown`] stops the
/// worker gracefully, interrupting every fiber still running on it, and waits for its thread to
/// exit — unless it is called on that very thread, where it only requests the stop. Dropping the
/// last handle requests the same stop without waiting for it, so the thread never outlives its
/// work.
///
/// ```
/// use effect_rt::{Context, Effect, Exit, Value, Worker};
///
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let worker = Worker::new("cart-worker")?;
/// let on_worker = Effect::from_fn(|| {
///     Exit::Success(Value::owned(std::thread::current().name().map(String::from)))
/// });
/// let exit = worker.run(on_worker, Context::empty()).await;
/// assert!(matches!(exit, Exit::Success(name)
///     if name.downcast_ref::<Option<String>>() == Some(&Some(String::from("cart-worker")))));
/// worker.shutdown().await;
/// # Ok::<(), std::io::Error>(())
/// # }).unwrap();
/// ```
#[derive(Clone)]
pub struct Worker {
    handle: Arc<Handle>,
}

impl Worker {
    /// Starts a worker on a new OS thread named `label`.
    ///
    /// # Errors
    ///
    /// Returns an [`io::ErrorKind::InvalidInput`] error when `label` contains a NUL byte, which
    /// no thread name can, and the operating system's error when the thread or its Tokio runtime
    /// cannot be created.
    pub fn new(label: impl Into<String>) -> io::Result<Self> {
        let label = label.into();
        if label.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a worker label cannot contain a NUL byte",
            ));
        }
        let runtime = Unstarted(Some(Builder::new_current_thread().enable_all().build()?));
        let (scheduler, driver) = FifoScheduler::new();
        let scheduler: Arc<dyn Scheduler> = Arc::new(scheduler);
        let name = label.clone();
        let shared = Arc::new(Shared {
            scheduler: Arc::new(scheduler),
            tracker: Arc::new(Tracker::new(label)),
            stop: watch::channel(false).0,
        });
        let (finish_signal, finished) = watch::channel(());
        let serving = Arc::clone(&shared);
        let thread = thread::Builder::new().name(name).spawn(move || {
            let mut runtime = runtime;
            if let Some(runtime) = runtime.0.take() {
                runtime.block_on(LocalSet::new().run_until(serving.serve(driver)));
            }
            drop(finish_signal);
        })?;
        let thread_id = thread.thread().id();
        let join = ThreadJoin { thread: Mutex::new(Some(thread)), joined: watch::channel(false).0 };
        let handle = Handle { shared, thread_id, finished, join: Arc::new(join) };
        Ok(Self { handle: Arc::new(handle) })
    }

    /// The worker's label, which also names its thread.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.handle.shared.tracker.label
    }

    /// Starts `effect` on a new root fiber on this worker, with `context` and the worker's
    /// scheduler as its [`references::SCHEDULER`], and returns a future of its exit.
    ///
    /// The fiber starts at once, before the future is polled. Dropping the future before the
    /// fiber finishes interrupts the fiber, which still runs its finalizers on the worker. Once
    /// the worker is shutting down, the future completes with a defect, unless one of the
    /// worker's own unfinished fibers calls it, as [`Worker::shutdown`] describes.
    pub fn run(&self, effect: Effect, context: Context) -> WorkerRunFuture {
        WorkerRunFuture { awaiting: Awaiting::new(self.run_fork(effect, context)) }
    }

    /// Starts `effect` on a new root fiber on this worker, as [`Worker::run`] does, and returns
    /// the fiber without waiting. Once the worker is shutting down, the fiber has already
    /// finished with a defect, unless one of the worker's own unfinished fibers calls it, as
    /// [`Worker::shutdown`] describes.
    #[must_use]
    pub fn run_fork(&self, effect: Effect, context: Context) -> Arc<Fiber> {
        spawn(effect, self.handle.shared.on_worker(context), None, true, false)
    }

    /// Stops the worker: it accepts no more work, interrupts every fiber still running on it —
    /// those [`Worker::run`] and [`Worker::run_fork`] started and every fiber they forked,
    /// daemons and detached fibers included — and waits for all of them and their finalizers to
    /// finish before it stops its scheduler and its thread.
    ///
    /// From the moment the stop is requested, new work finishes at once with a defect, whether
    /// it comes through [`Worker::run`], [`Worker::run_fork`], or a context captured from one of
    /// the worker's fibers. Only the worker's own unfinished fibers may still start fibers, as
    /// finalizers forking cleanup work do; those are interrupted at once and awaited too.
    ///
    /// Called outside the worker, it completes once the worker's thread has exited, its
    /// thread-local destructors included; every call, concurrent ones and calls on clones
    /// included, waits for that same exit. Each caller asks the blocking pool of the Tokio
    /// runtime running it to join the thread, and the first pool to start does, so waiting does
    /// not block the caller's thread and a caller that stops waiting holds back no other. With no
    /// runtime, or one that is shutting down and no longer runs blocking work, the caller joins
    /// the thread on its own thread.
    ///
    /// Called on the worker's own thread, as by an effect running on the worker, it requests the
    /// stop and completes at once, since the thread cannot wait for its own exit. The calling
    /// fiber is interrupted like every other, so it and its finalizers finish before the thread
    /// exits; an uninterruptible caller runs on until its region ends.
    pub async fn shutdown(&self) {
        let handle = &self.handle;
        handle.shared.request_stop();
        if thread::current().id() == handle.thread_id {
            return;
        }
        let mut finished = handle.finished.clone();
        // The worker thread never signals; finishing its work closes the channel. Waiting for
        // that first keeps the blocking pool free while the worker drains.
        while finished.changed().await.is_ok() {}
        let mut joined = handle.join.joined.subscribe();
        loop {
            // Seen before attempting, so an attempt dropped unrun from now on wakes this wait.
            if *joined.borrow_and_update() {
                return;
            }
            handle.join.attempt();
            if *joined.borrow() {
                return;
            }
            // The handle keeps the sender alive, so this waits for the join or a dropped attempt.
            if joined.changed().await.is_err() {
                return;
            }
        }
    }
}

impl fmt::Debug for Worker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Worker")
            .field("label", &self.label())
            .field("accepting", &self.handle.shared.tracker.is_open())
            .finish()
    }
}

/// The future [`Worker::run`] returns: the exit of an effect running on a worker.
///
/// Dropping it before the effect finishes interrupts the effect's fiber.
#[must_use = "dropping the future interrupts the effect"]
pub struct WorkerRunFuture {
    awaiting: Awaiting,
}

impl WorkerRunFuture {
    /// The fiber running the effect on the worker.
    #[must_use]
    pub fn fiber(&self) -> &Arc<Fiber> {
        self.awaiting.fiber()
    }
}

impl Future for WorkerRunFuture {
    type Output = Exit;

    fn poll(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Exit> {
        self.awaiting.poll_exit(cx)
    }
}

impl fmt::Debug for WorkerRunFuture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerRunFuture").field("fiber", self.fiber()).finish_non_exhaustive()
    }
}
