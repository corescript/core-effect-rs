use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::cause::{Cause, Failure};
use crate::effect::{AsyncStart, Effect};
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::fiber_id::FiberId;
use crate::fork::ForkOptions;
use crate::sync::lock;
use crate::value::Value;

/// Copies a typed failure so the copy shares nothing with the original.
pub type FailureCopier = Arc<dyn Fn(&Failure) -> Failure + Send + Sync>;

/// What running a fiber under a key that already holds one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RunPolicy {
    /// Interrupt the fiber the key holds and supervise the new one in its place.
    #[default]
    Replace,
    /// Leave the fiber the key holds in place; the new fiber is interrupted instead.
    KeepExisting,
}

/// How [`FiberRegistry::run`] treats an occupied key and a closed registry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RegistryRunOptions {
    /// What to do when the key already holds a fiber.
    pub policy: RunPolicy,
    /// Interrupt the calling fiber, instead of returning an interrupted fiber, when the registry
    /// is closed.
    pub interrupt_caller_when_closed: bool,
}

/// How the registry's `join` ends: still waiting, with the first failure, or after closing.
#[derive(Clone)]
enum Outcome {
    Pending,
    Failed(Cause),
    Closed,
}

struct Running<K> {
    by_key: HashMap<K, Arc<Fiber>>,
    /// Every fiber still finishing, including replaced ones that are being interrupted.
    all: HashMap<FiberId, Arc<Fiber>>,
    /// Keys a [`RunPolicy::KeepExisting`] run is starting a fiber for, so concurrent runs see them taken.
    reserved: HashSet<K>,
}

/// How a run may start: the registry is closed, the key is taken, or it may fork.
enum Start {
    Closed,
    Occupied,
    Fork { reserved: bool },
}

struct Registry<K> {
    /// The interruptor the registry's own interruptions carry, so they do not count as failures.
    id: FiberId,
    copy_failure: FailureCopier,
    running: Mutex<Option<Running<K>>>,
    size: watch::Sender<usize>,
    outcome: watch::Sender<Outcome>,
}

/// Fibers supervised by key until a scope closes: the runtime behind `FiberSet`, `FiberMap`,
/// and `FiberHandle`.
///
/// Running a fiber under a key interrupts the fiber the key held. A fiber leaves the registry
/// when it finishes; the first that fails with more than interruption ends [`join`] with a copy
/// of its cause, and closing the registry interrupts every fiber and ends `join` successfully.
///
/// [`join`]: FiberRegistry::join
pub struct FiberRegistry<K> {
    registry: Arc<Registry<K>>,
}

impl<K: Eq + Hash + Clone + Send + Sync + 'static> FiberRegistry<K> {
    /// An open, empty registry; `copy_failure` copies the failures `join` reports.
    #[must_use]
    pub fn new(copy_failure: FailureCopier) -> Self {
        let registry = Registry {
            id: FiberId::next(),
            copy_failure,
            running: Mutex::new(Some(Running {
                by_key: HashMap::new(),
                all: HashMap::new(),
                reserved: HashSet::new(),
            })),
            size: watch::channel(0).0,
            outcome: watch::channel(Outcome::Pending).0,
        };
        Self { registry: Arc::new(registry) }
    }

    /// Supervises `fiber` under `key`, interrupting the fiber the key held. A closed registry,
    /// or an occupied key under [`RunPolicy::KeepExisting`], interrupts `fiber` instead.
    pub fn set(&self, key: K, fiber: &Arc<Fiber>, policy: RunPolicy) {
        self.supervise(key, fiber, policy, false);
    }

    /// [`set`](Self::set), also releasing the key's reservation when this run holds it.
    fn supervise(&self, key: K, fiber: &Arc<Fiber>, policy: RunPolicy, reserved: bool) {
        let registry = &self.registry;
        let mut running = lock(&registry.running);
        let Some(state) = running.as_mut() else {
            drop(running);
            fiber.interrupt_fork(Some(registry.id));
            return;
        };
        if reserved {
            state.reserved.remove(&key);
        }
        if let Some(held) = state.by_key.get(&key) {
            if Arc::ptr_eq(held, fiber) {
                return;
            }
            if policy == RunPolicy::KeepExisting {
                drop(running);
                fiber.interrupt_fork(Some(registry.id));
                return;
            }
        }
        let replaced = state.by_key.insert(key.clone(), Arc::clone(fiber));
        state.all.insert(fiber.id(), Arc::clone(fiber));
        registry.size.send_replace(state.by_key.len());
        drop(running);
        if let Some(replaced) = replaced {
            replaced.interrupt_fork(Some(registry.id));
        }
        let (observer, observed) = (Arc::clone(registry), Arc::clone(fiber));
        fiber.on_done(Box::new(move || observer.finished(&key, &observed)));
    }

    /// Forks `effect` as a daemon fiber with the caller's context, started at once as Effect's
    /// `FiberMap.run` does, and supervises it under `key`, succeeding with the fiber.
    pub fn run(&self, key: K, effect: Effect, options: RegistryRunOptions) -> Effect {
        self.start(effect, options, Some(key.clone()), move |_| key.clone())
    }

    fn start(
        &self,
        effect: Effect,
        options: RegistryRunOptions,
        known_key: Option<K>,
        key_of: impl Fn(&Fiber) -> K + Send + Sync + 'static,
    ) -> Effect {
        let (registry, key_of) = (self.clone(), Arc::new(key_of));
        let starting = Effect::suspend(move || {
            let interrupted = || {
                Effect::once(Exit::Success(Value::owned(Fiber::interrupted(Some(
                    registry.registry.id,
                )))))
            };
            let reserved = match registry.begin(known_key.as_ref(), options.policy) {
                Start::Closed if options.interrupt_caller_when_closed => {
                    return Effect::interrupt();
                }
                Start::Closed | Start::Occupied => return interrupted(),
                Start::Fork { reserved } => reserved,
            };
            let (registry, key_of, known_key) =
                (registry.clone(), Arc::clone(&key_of), known_key.clone());
            effect.clone().fork_daemon(ForkOptions::new().with_start_immediately(true)).flat_map(
                move |fiber| match fiber.take::<Arc<Fiber>>() {
                    Ok(fiber) => {
                        registry.supervise(key_of(&fiber), &fiber, options.policy, reserved);
                        Effect::once(Exit::Success(Value::owned(fiber)))
                    }
                    Err(defect) => {
                        registry.unreserve(known_key.as_ref().filter(|_| reserved));
                        Effect::die(defect)
                    }
                },
            )
        });
        // Interruption between reserving a key and supervising the fiber would leave the key
        // reserved for good.
        starting.uninterruptible()
    }

    /// Checks whether a run may start and, for a [`RunPolicy::KeepExisting`] run, reserves its
    /// key.
    fn begin(&self, key: Option<&K>, policy: RunPolicy) -> Start {
        let mut running = lock(&self.registry.running);
        let Some(state) = running.as_mut() else {
            return Start::Closed;
        };
        match key.filter(|_| policy == RunPolicy::KeepExisting) {
            Some(key) if state.by_key.contains_key(key) || state.reserved.contains(key) => {
                Start::Occupied
            }
            Some(key) => {
                state.reserved.insert(key.clone());
                Start::Fork { reserved: true }
            }
            None => Start::Fork { reserved: false },
        }
    }

    fn unreserve(&self, key: Option<&K>) {
        if let (Some(key), Some(state)) = (key, lock(&self.registry.running).as_mut()) {
            state.reserved.remove(key);
        }
    }

    /// The fiber `key` holds.
    #[must_use]
    pub fn get(&self, key: &K) -> Option<Arc<Fiber>> {
        lock(&self.registry.running).as_ref().and_then(|state| state.by_key.get(key).cloned())
    }

    /// Whether `key` holds a fiber.
    #[must_use]
    pub fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// How many keys hold a fiber; `0` once closed.
    #[must_use]
    pub fn len(&self) -> usize {
        *self.registry.size.borrow()
    }

    /// Whether no key holds a fiber, as is the case once closed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the registry has closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        lock(&self.registry.running).is_none()
    }

    /// Interrupts the fiber `key` holds and waits for it.
    pub fn remove(&self, key: K) -> Effect {
        let registry = self.clone();
        Effect::suspend(move || {
            interrupt_all(registry.registry.id, registry.get(&key).into_iter().collect())
        })
    }

    /// Interrupts every fiber and waits for them, leaving the registry open.
    pub fn clear(&self) -> Effect {
        let registry = self.clone();
        Effect::suspend(move || {
            let fibers = lock(&registry.registry.running)
                .as_ref()
                .map(|state| state.all.values().cloned().collect());
            interrupt_all(registry.registry.id, fibers.unwrap_or_default())
        })
    }

    /// Closes the registry: interrupts every fiber, waits for them, and ends `join`.
    pub fn close(&self) -> Effect {
        let registry = Arc::clone(&self.registry);
        Effect::suspend(move || {
            let Some(state) = lock(&registry.running).take() else {
                return Effect::unit();
            };
            registry.size.send_replace(0);
            let outcome = Arc::clone(&registry);
            interrupt_all(registry.id, state.all.into_values().collect()).ensuring(Effect::from_fn(
                move || {
                    outcome.outcome.send_if_modified(|outcome| outcome.settle(Outcome::Closed));
                    Exit::unit()
                },
            ))
        })
    }

    /// Waits until a supervised fiber fails, failing with a fresh copy of its cause, or until the
    /// registry closes, succeeding.
    pub fn join(&self) -> Effect {
        let registry = Arc::clone(&self.registry);
        Effect::async_with(move |_| {
            let registry = Arc::clone(&registry);
            let mut outcome = registry.outcome.subscribe();
            AsyncStart::new(async move {
                let failure =
                    match outcome.wait_for(|outcome| !matches!(outcome, Outcome::Pending)).await {
                        Ok(settled) => match &*settled {
                            Outcome::Failed(cause) => Some(registry.copy(cause)),
                            Outcome::Pending | Outcome::Closed => None,
                        },
                        Err(_) => None,
                    };
                failure.map_or_else(Exit::unit, Exit::Failure)
            })
        })
    }

    /// Waits until no key holds a fiber, or the registry closes.
    pub fn await_empty(&self) -> Effect {
        let registry = Arc::clone(&self.registry);
        Effect::async_with(move |_| {
            let mut size = registry.size.subscribe();
            AsyncStart::new(async move {
                drop(size.wait_for(|size| *size == 0).await);
                Exit::unit()
            })
        })
    }
}

impl FiberRegistry<FiberId> {
    /// Forks `effect` as a daemon fiber with the caller's context and supervises it under its
    /// own id, succeeding with the fiber; a closed registry gives an interrupted fiber.
    pub fn run_by_id(&self, effect: Effect) -> Effect {
        self.start(effect, RegistryRunOptions::default(), None, Fiber::id)
    }
}

impl Outcome {
    fn settle(&mut self, settled: Self) -> bool {
        let pending = matches!(self, Self::Pending);
        if pending {
            *self = settled;
        }
        pending
    }
}

impl<K> Registry<K> {
    fn copy(&self, cause: &Cause) -> Cause {
        cause.map_failures(|failure| (self.copy_failure)(failure))
    }
}

impl<K: Eq + Hash> Registry<K> {
    fn finished(&self, key: &K, fiber: &Arc<Fiber>) {
        let failure = fiber.peek_exit(|exit| {
            exit.and_then(Exit::cause)
                .filter(|cause| !cause.is_interrupted_only())
                .map(|cause| self.copy(cause))
        });
        let mut running = lock(&self.running);
        let Some(state) = running.as_mut() else {
            return;
        };
        state.all.remove(&fiber.id());
        if state.by_key.get(key).is_some_and(|held| Arc::ptr_eq(held, fiber)) {
            state.by_key.remove(key);
            self.size.send_replace(state.by_key.len());
        }
        drop(running);
        if let Some(cause) = failure {
            self.outcome.send_if_modified(|outcome| outcome.settle(Outcome::Failed(cause)));
        }
    }
}

/// Interrupts `fibers` on behalf of `by` and waits for each to finish.
fn interrupt_all(by: FiberId, fibers: Vec<Arc<Fiber>>) -> Effect {
    for fiber in &fibers {
        fiber.interrupt_fork(Some(by));
    }
    Effect::async_with(move |_| {
        let fibers = fibers.clone();
        AsyncStart::new(async move {
            for fiber in fibers {
                fiber.wait().await;
            }
            Exit::unit()
        })
    })
}

impl<K> Clone for FiberRegistry<K> {
    fn clone(&self) -> Self {
        Self { registry: Arc::clone(&self.registry) }
    }
}

impl<K> fmt::Debug for FiberRegistry<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiberRegistry")
            .field("len", &*self.registry.size.borrow())
            .field("closed", &lock(&self.registry.running).is_none())
            .finish_non_exhaustive()
    }
}
