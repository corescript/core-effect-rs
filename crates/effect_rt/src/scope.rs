use std::fmt;
use std::mem;
use std::sync::{Arc, Mutex, Weak};

use crate::cause::Cause;
use crate::concurrency::Concurrency;
use crate::effect::{Effect, ExitFn};
use crate::exit::{ErasedExit, Exit};
use crate::sync::lock;
use crate::value::Value;

/// How a scope runs its finalizers when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExecutionStrategy {
    /// One at a time, in reverse order of registration.
    #[default]
    Sequential,
    /// All at once.
    Parallel,
    /// At most this many at once.
    ParallelN(usize),
}

/// Identifies a finalizer registered on a [`Scope`], so it can be removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FinalizerKey(u64);

#[derive(Default)]
struct State {
    next_key: u64,
    finalizers: Vec<(FinalizerKey, ExitFn)>,
    closed: Option<ErasedExit>,
    parent: Option<(Weak<Inner>, FinalizerKey)>,
}

struct Inner {
    strategy: ExecutionStrategy,
    state: Mutex<State>,
}

/// A registry of finalizers that run, uninterruptibly, when the scope closes.
///
/// Finalizers receive the closing exit without its values ([`Exit::erased`]). A finalizer
/// added after the scope closed runs at once with the exit the scope closed with.
#[derive(Clone)]
pub struct Scope {
    inner: Arc<Inner>,
}

impl Scope {
    /// An open scope running its finalizers with `strategy`.
    #[must_use]
    pub fn new(strategy: ExecutionStrategy) -> Self {
        Self { inner: Arc::new(Inner { strategy, state: Mutex::default() }) }
    }

    /// How the scope runs its finalizers.
    #[must_use]
    pub fn strategy(&self) -> ExecutionStrategy {
        self.inner.strategy
    }

    /// Whether the scope has closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        lock(&self.inner.state).closed.is_some()
    }

    /// Registers `finalizer` now, or returns the exit the scope already closed with.
    ///
    /// # Errors
    ///
    /// Returns the closing exit, without its values, when the scope has already closed; the
    /// finalizer is not registered.
    pub fn add_finalizer_sync(
        &self,
        finalizer: impl Fn(&Exit) -> Effect + Send + Sync + 'static,
    ) -> Result<FinalizerKey, Exit> {
        self.register(Arc::new(finalizer))
    }

    fn register(&self, finalizer: ExitFn) -> Result<FinalizerKey, Exit> {
        let mut state = lock(&self.inner.state);
        if let Some(closed) = &state.closed {
            return Err(closed.to_exit());
        }
        let key = FinalizerKey(state.next_key);
        state.next_key += 1;
        state.finalizers.push((key, finalizer));
        Ok(key)
    }

    /// Registers `finalizer`, succeeding with `Some(key)`; on a closed scope it runs the finalizer
    /// at once with the closing exit and succeeds with `None`.
    pub fn add_finalizer(
        &self,
        finalizer: impl Fn(&Exit) -> Effect + Send + Sync + 'static,
    ) -> Effect {
        let scope = self.clone();
        let finalizer: ExitFn = Arc::new(finalizer);
        Effect::suspend(move || match scope.register(Arc::clone(&finalizer)) {
            Ok(key) => Effect::once(Exit::Success(Value::owned(Some(key)))),
            Err(closed) => {
                finalizer(&closed).uninterruptible().map(|_| Value::owned(None::<FinalizerKey>))
            }
        })
    }

    /// Unregisters a finalizer; a finalizer already run or removed is ignored.
    pub fn remove_finalizer(&self, key: FinalizerKey) {
        lock(&self.inner.state).finalizers.retain(|(registered, _)| *registered != key);
    }

    /// Closes the scope with `exit`, running its finalizers uninterruptibly with the scope's
    /// strategy. Fails with the combined causes of any finalizers that failed, after all have run.
    /// Closing a closed scope does nothing.
    pub fn close(&self, exit: Exit) -> Effect {
        let scope = self.clone();
        let exit = Arc::new(ErasedExit::of(&exit));
        Effect::suspend(move || {
            let Some(finalizers) = scope.mark_closed(&exit) else {
                return Effect::unit();
            };
            run_finalizers(finalizers, Arc::clone(&exit), scope.strategy())
        })
        .uninterruptible()
    }

    /// Opens a child scope that closes when this one does, succeeding with it (a `Scope`). The
    /// child uses `strategy`, or this scope's strategy when `None`.
    pub fn fork(&self, strategy: Option<ExecutionStrategy>) -> Effect {
        let parent = self.clone();
        Effect::suspend(move || {
            let child = Self::new(strategy.unwrap_or(parent.strategy()));
            let closing = child.clone();
            match parent.add_finalizer_sync(move |exit| closing.close(exit.erased())) {
                Ok(key) => {
                    lock(&child.inner.state).parent = Some((Arc::downgrade(&parent.inner), key));
                    Effect::once(Exit::Success(Value::owned(child)))
                }
                Err(closed) => child.close(closed).map(move |_| Value::owned(child.clone())),
            }
        })
    }

    fn mark_closed(&self, exit: &ErasedExit) -> Option<Vec<ExitFn>> {
        let (finalizers, parent) = {
            let mut state = lock(&self.inner.state);
            if state.closed.is_some() {
                return None;
            }
            state.closed = Some(exit.clone());
            (mem::take(&mut state.finalizers), state.parent.take())
        };
        if let Some((parent, key)) = parent
            && let Some(inner) = parent.upgrade()
        {
            Self { inner }.remove_finalizer(key);
        }
        Some(finalizers.into_iter().rev().map(|(_, finalizer)| finalizer).collect())
    }
}

impl Default for Scope {
    /// An open scope running its finalizers [sequentially](ExecutionStrategy::Sequential).
    fn default() -> Self {
        Self::new(ExecutionStrategy::default())
    }
}

fn run_finalizers(
    finalizers: Vec<ExitFn>,
    exit: Arc<ErasedExit>,
    strategy: ExecutionStrategy,
) -> Effect {
    let failures = Arc::new(Mutex::new(Cause::empty()));
    let guarded = finalizers.into_iter().map(|finalizer| {
        let (exit, failures) = (Arc::clone(&exit), Arc::clone(&failures));
        Effect::suspend(move || finalizer(&exit.to_exit())).catch_cause(move |cause| {
            let mut failures = lock(&failures);
            *failures = mem::take(&mut *failures).combine(cause);
            Effect::unit()
        })
    });
    let all = match strategy {
        ExecutionStrategy::Sequential => guarded.fold(Effect::unit(), Effect::zip_right),
        ExecutionStrategy::Parallel => Effect::all(guarded, Concurrency::Unbounded),
        ExecutionStrategy::ParallelN(limit) => Effect::all(guarded, Concurrency::Bounded(limit)),
    };
    all.zip_right(Effect::suspend(move || {
        let failures = mem::take(&mut *lock(&failures));
        if failures.is_empty() { Effect::unit() } else { Effect::once(Exit::Failure(failures)) }
    }))
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("Scope")
            .field("strategy", &self.inner.strategy)
            .field("finalizers", &state.finalizers.len())
            .field("closed", &state.closed.is_some())
            .finish()
    }
}
