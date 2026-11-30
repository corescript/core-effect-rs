use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};

use tokio::sync::Notify;

use crate::cause::RawCause;
use crate::context::RawContext;
use crate::defect::Defect;
use crate::effect::{AsyncStart, RawEffect};
use crate::exit::RawExit;
use crate::fiber_id::FiberId;
use crate::sync::lock;
use crate::value::RawValue;

tokio::task_local! {
    pub(crate) static CURRENT_FIBER: Arc<RawFiber>;
}

/// The identifier of the fiber running the current task, if any.
///
/// Diagnostics such as `tracing` layers use it to correlate events with fibers.
#[must_use]
pub fn current_fiber_id() -> Option<FiberId> {
    CURRENT_FIBER.try_with(|fiber| fiber.id).ok()
}

/// A callback run once when a fiber finishes.
type Observer = Box<dyn FnOnce() + Send>;

/// A flag set once, with waiters woken when it is.
#[derive(Default)]
struct Signal {
    set: AtomicBool,
    notify: Notify,
}

impl Signal {
    fn is_set(&self) -> bool {
        self.set.load(Ordering::Acquire)
    }

    fn raise(&self) {
        self.set.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_set() {
                return;
            }
            notified.await;
        }
    }
}

/// A running or finished fiber: a lightweight thread of effect execution on a Tokio task.
///
/// Interruption is cooperative: [`RawFiber::interrupt_fork`] asks the fiber to stop, and the
/// fiber honors it at its next interruptible point after running the finalizers in scope. It
/// never aborts the fiber's Tokio task.
pub struct RawFiber {
    id: FiberId,
    context: RwLock<RawContext>,
    parent: Option<Weak<RawFiber>>,
    interrupt: Signal,
    interruptors: Mutex<Vec<Option<FiberId>>>,
    children: Mutex<HashMap<FiberId, Arc<RawFiber>>>,
    done: Signal,
    exit: Mutex<Option<RawExit>>,
    outcome: Mutex<Option<RawExit>>,
    /// Observers to call on completion; `None` once they have been called.
    observers: Mutex<Option<Vec<Observer>>>,
}

impl RawFiber {
    pub(crate) fn new(context: RawContext, parent: Option<&Arc<RawFiber>>) -> Arc<Self> {
        Arc::new(Self {
            id: FiberId::next(),
            context: RwLock::new(context),
            parent: parent.map(Arc::downgrade),
            interrupt: Signal::default(),
            interruptors: Mutex::default(),
            children: Mutex::default(),
            done: Signal::default(),
            exit: Mutex::default(),
            outcome: Mutex::default(),
            observers: Mutex::new(Some(Vec::new())),
        })
    }

    /// A fiber that never ran, already interrupted by `by`.
    pub(crate) fn interrupted(by: Option<FiberId>) -> Arc<Self> {
        let fiber = Self::new(RawContext::empty(), None);
        fiber.complete(RawExit::interrupt(by));
        fiber
    }

    /// The fiber's identifier.
    #[must_use]
    pub fn id(&self) -> FiberId {
        self.id
    }

    /// A snapshot of the fiber's current context.
    #[must_use]
    pub fn context(&self) -> RawContext {
        self.context.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub(crate) fn set_context(&self, context: RawContext) {
        *self.context.write().unwrap_or_else(std::sync::PoisonError::into_inner) = context;
    }

    /// Whether the fiber has finished.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.done.is_set()
    }

    /// Asks the fiber to stop, on behalf of `by` (or from outside any fiber when `None`), without
    /// waiting for it.
    pub fn interrupt_fork(&self, by: Option<FiberId>) {
        {
            let mut interruptors = lock(&self.interruptors);
            if !interruptors.contains(&by) {
                interruptors.push(by);
            }
        }
        self.interrupt.raise();
    }

    pub(crate) fn is_interrupt_requested(&self) -> bool {
        self.interrupt.is_set()
    }

    pub(crate) async fn interrupt_requested(&self) {
        self.interrupt.wait().await;
    }

    pub(crate) fn interrupt_cause(&self) -> RawCause {
        lock(&self.interruptors)
            .iter()
            .fold(RawCause::empty(), |cause, by| cause.combine(RawCause::interrupt(*by)))
    }

    /// Waits until the fiber has finished.
    pub async fn wait(&self) {
        self.done.wait().await;
    }

    /// Moves the fiber's exit out, once it has finished; later calls return `None`.
    #[must_use]
    pub fn take_exit(&self) -> Option<RawExit> {
        lock(&self.exit).take()
    }

    /// What the fiber's exit was, without its values, once it has finished.
    #[must_use]
    pub fn poll_exit(&self) -> Option<RawExit> {
        lock(&self.outcome).as_ref().map(RawExit::erased)
    }

    /// Waits, interruptibly, for the fiber to finish, then succeeds with its [`RawExit`].
    #[must_use]
    pub fn await_exit(self: &Arc<Self>) -> RawEffect {
        let fiber = Arc::clone(self);
        RawEffect::async_with(move |_| {
            let fiber = Arc::clone(&fiber);
            AsyncStart::new(async move {
                fiber.wait().await;
                match fiber.take_exit() {
                    Some(exit) => RawExit::Success(RawValue::owned(exit)),
                    None => RawExit::die(Defect::new(format!(
                        "the exit of fiber {} was already taken",
                        fiber.id
                    ))),
                }
            })
        })
    }

    /// Waits for the fiber, then ends with its exit: its value or its failure.
    #[must_use]
    pub fn join(self: &Arc<Self>) -> RawEffect {
        self.await_exit().flat_map(|exit| match exit.take::<RawExit>() {
            Ok(exit) => RawEffect::once(exit),
            Err(defect) => RawEffect::die(defect),
        })
    }

    /// Interrupts the fiber on behalf of the running fiber, then waits for it and succeeds with
    /// its [`RawExit`].
    #[must_use]
    pub fn interrupt(self: &Arc<Self>) -> RawEffect {
        let fiber = Arc::clone(self);
        RawEffect::with_fiber(move |current| {
            fiber.interrupt_fork(Some(current.id()));
            fiber.await_exit()
        })
    }

    pub(crate) fn add_child(&self, child: &Arc<RawFiber>) {
        lock(&self.children).insert(child.id, Arc::clone(child));
    }

    pub(crate) fn take_children(&self) -> Vec<Arc<RawFiber>> {
        lock(&self.children).drain().map(|(_, child)| child).collect()
    }

    pub(crate) fn complete(&self, exit: RawExit) {
        *lock(&self.outcome) = Some(exit.erased());
        *lock(&self.exit) = Some(exit);
        if let Some(parent) = self.parent.as_ref().and_then(Weak::upgrade) {
            lock(&parent.children).remove(&self.id);
        }
        // Observers run before waiters wake, so they see the exit before a joiner takes it.
        let observers = lock(&self.observers).take().unwrap_or_default();
        for observer in observers {
            observer();
        }
        self.done.raise();
    }

    /// Calls `observer` once the fiber has finished, before any waiter can take its exit:
    /// immediately if it already has.
    pub(crate) fn on_done(&self, observer: Observer) {
        let mut observers = lock(&self.observers);
        match observers.as_mut() {
            Some(pending) => pending.push(observer),
            None => {
                drop(observers);
                observer();
            }
        }
    }

    /// Calls `f` with the fiber's exit, if it has finished and no one has taken it.
    pub(crate) fn peek_exit<T>(&self, f: impl FnOnce(Option<&RawExit>) -> T) -> T {
        f(lock(&self.exit).as_ref())
    }
}

impl fmt::Debug for RawFiber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawFiber")
            .field("id", &self.id)
            .field("done", &self.is_done())
            .finish_non_exhaustive()
    }
}

/// The fiber an effect is running on, as [`RawEffect::with_fiber`] sees it.
pub struct CurrentFiber<'a> {
    pub(crate) fiber: &'a Arc<RawFiber>,
    pub(crate) interruptible: bool,
}

impl CurrentFiber<'_> {
    /// The fiber's identifier.
    #[must_use]
    pub fn id(&self) -> FiberId {
        self.fiber.id
    }

    /// The fiber's current context.
    #[must_use]
    pub fn context(&self) -> RawContext {
        self.fiber.context()
    }

    /// Whether the fiber is in an interruptible region.
    #[must_use]
    pub fn is_interruptible(&self) -> bool {
        self.interruptible
    }

    /// The fiber itself, to fork children of or to interrupt.
    #[must_use]
    pub fn fiber(&self) -> &Arc<RawFiber> {
        self.fiber
    }
}

impl fmt::Debug for CurrentFiber<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CurrentFiber")
            .field("id", &self.id())
            .field("interruptible", &self.interruptible)
            .finish()
    }
}
