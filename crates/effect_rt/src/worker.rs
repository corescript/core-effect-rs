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
use crate::fiber::Fiber;
use crate::fiber_id::FiberId;
use crate::fork::spawn;
use crate::references;
use crate::runtime::Awaiting;
use crate::scheduler::{FifoDriver, FifoScheduler, Scheduler};
use crate::sync::lock;

/// The context key under which a worker's fibers, and every fiber they fork however they fork
/// it, find the worker's [`Tracker`].
const TRACKER: &str = "effect/rt/WorkerFibers";

/// Starts tracking `fiber` when `context` is a worker's, as every fiber started on a worker is.
pub(crate) fn track(context: &Context, fiber: &Arc<Fiber>) {
    if let Some(tracker) = context.get_as::<Tracker>(TRACKER) {
        tracker.track(fiber);
    }
}

#[derive(Default)]
struct Fibers {
    running: HashMap<FiberId, Arc<Fiber>>,
    /// Set once the worker stops: it accepts no more work and interrupts each fiber that starts.
    stopping: bool,
}

/// Every unfinished fiber of a worker, so stopping the worker can interrupt them all and wait
/// for their finalizers.
#[derive(Default)]
struct Tracker {
    fibers: Mutex<Fibers>,
    /// Woken when the last running fiber finishes.
    settled: Notify,
}

impl Tracker {
    fn track(self: &Arc<Self>, fiber: &Arc<Fiber>) {
        let stopping = {
            let mut fibers = lock(&self.fibers);
            fibers.running.insert(fiber.id(), Arc::clone(fiber));
            fibers.stopping
        };
        if stopping {
            fiber.interrupt_fork(None);
        }
        let (tracker, id) = (Arc::downgrade(self), fiber.id());
        fiber.on_done(Box::new(move || {
            if let Some(tracker) = Weak::upgrade(&tracker) {
                tracker.finished(id);
            }
        }));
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

    fn is_stopping(&self) -> bool {
        lock(&self.fibers).stopping
    }

    /// Stops accepting work, interrupts every fiber, including those that start meanwhile, and
    /// waits until all have finished.
    async fn stop(&self) {
        let running: Vec<Arc<Fiber>> = {
            let mut fibers = lock(&self.fibers);
            fibers.stopping = true;
            fibers.running.values().cloned().collect()
        };
        for fiber in running {
            fiber.interrupt_fork(None);
        }
        loop {
            let mut settled = pin!(self.settled.notified());
            settled.as_mut().enable();
            if lock(&self.fibers).running.is_empty() {
                return;
            }
            settled.await;
        }
    }
}

/// What a worker's handles and its thread share.
struct Shared {
    label: String,
    /// The worker's scheduler, as the `effect/Scheduler` reference stores it.
    scheduler: Arc<dyn Any + Send + Sync>,
    tracker: Arc<Tracker>,
    stop: watch::Sender<bool>,
}

impl Shared {
    fn request_stop(&self) {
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
    /// The worker thread until a shutdown starts joining it.
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Closes when the worker thread has finished its work.
    finished: watch::Receiver<()>,
    /// Set once the worker thread has exited and been joined.
    joined: Arc<watch::Sender<bool>>,
}

impl Handle {
    /// Starts joining the worker thread unless a shutdown already has, off the caller's Tokio
    /// worker thread when a Tokio runtime runs the caller, and sets `joined` once it has exited.
    fn join_thread(&self) {
        let Some(thread) = lock(&self.thread).take() else {
            return;
        };
        let joined = Arc::clone(&self.joined);
        let join = move || {
            // A worker thread runs no user code outside fibers, which catch panics, so its
            // result says nothing a caller could act on.
            drop(thread.join());
            joined.send_replace(true);
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(join)),
            Err(_) => join(),
        }
    }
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
        let shared = Arc::new(Shared {
            label,
            scheduler: Arc::new(scheduler),
            tracker: Arc::default(),
            stop: watch::channel(false).0,
        });
        let (finish_signal, finished) = watch::channel(());
        let serving = Arc::clone(&shared);
        let thread = thread::Builder::new().name(shared.label.clone()).spawn(move || {
            let mut runtime = runtime;
            if let Some(runtime) = runtime.0.take() {
                runtime.block_on(LocalSet::new().run_until(serving.serve(driver)));
            }
            drop(finish_signal);
        })?;
        let handle = Handle {
            shared,
            thread_id: thread.thread().id(),
            thread: Mutex::new(Some(thread)),
            finished,
            joined: Arc::new(watch::channel(false).0),
        };
        Ok(Self { handle: Arc::new(handle) })
    }

    /// The worker's label, which also names its thread.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.handle.shared.label
    }

    /// Starts `effect` on a new root fiber on this worker, with `context` and the worker's
    /// scheduler as its [`references::SCHEDULER`], and returns a future of its exit.
    ///
    /// The fiber starts at once, before the future is polled. Dropping the future before the
    /// fiber finishes interrupts the fiber, which still runs its finalizers on the worker. Once
    /// the worker has shut down, the future completes with a defect.
    pub fn run(&self, effect: Effect, context: Context) -> WorkerRunFuture {
        WorkerRunFuture { awaiting: Awaiting::new(self.run_fork(effect, context)) }
    }

    /// Starts `effect` on a new root fiber on this worker, as [`Worker::run`] does, and returns
    /// the fiber without waiting. Once the worker has shut down, the fiber has already finished
    /// with a defect.
    #[must_use]
    pub fn run_fork(&self, effect: Effect, context: Context) -> Arc<Fiber> {
        let shared = &self.handle.shared;
        if shared.tracker.is_stopping() {
            let defect = Defect::new(format!("the worker `{}` has shut down", shared.label));
            return Fiber::finished(Exit::die(defect));
        }
        spawn(effect, shared.on_worker(context), None, true, false)
    }

    /// Stops the worker: it accepts no more work, interrupts every fiber still running on it —
    /// those [`Worker::run`] and [`Worker::run_fork`] started and every fiber they forked,
    /// daemons and detached fibers included, as well as any that start meanwhile — and waits for
    /// all of them and their finalizers to finish before it stops its scheduler and its thread.
    ///
    /// Called outside the worker, it completes once the worker's thread has exited, its
    /// thread-local destructors included; every call, concurrent ones and calls on clones
    /// included, waits for that same exit. Waiting never blocks the caller's thread: the thread
    /// is joined on Tokio's blocking pool when a Tokio runtime runs the caller.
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
        handle.join_thread();
        let mut joined = handle.joined.subscribe();
        // The handle keeps the sender alive, so the wait ends only once the thread is joined.
        drop(joined.wait_for(|joined| *joined).await);
    }
}

impl fmt::Debug for Worker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Worker")
            .field("label", &self.label())
            .field("accepting", &!self.handle.shared.tracker.is_stopping())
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
