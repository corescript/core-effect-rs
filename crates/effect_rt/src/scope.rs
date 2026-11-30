use std::fmt;
use std::mem;
use std::sync::{Arc, Mutex, Weak};

use crate::cause::RawCause;
use crate::concurrency::Concurrency;
use crate::effect::{ExitFn, RawEffect};
use crate::exit::{ErasedExit, RawExit};
use crate::sync::lock;
use crate::value::RawValue;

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

/// Identifies a finalizer registered on a [`RawScope`], so it can be removed.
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
/// Finalizers receive the closing exit without its values ([`RawExit::erased`]). A finalizer
/// added after the scope closed runs at once with the exit the scope closed with.
#[derive(Clone)]
pub struct RawScope {
    inner: Arc<Inner>,
}

impl RawScope {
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
    pub fn add_finalizer_now(&self, finalizer: ExitFn) -> Result<FinalizerKey, RawExit> {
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
    #[must_use]
    pub fn add_finalizer(
        &self,
        finalizer: impl Fn(&RawExit) -> RawEffect + Send + Sync + 'static,
    ) -> RawEffect {
        let scope = self.clone();
        let finalizer: ExitFn = Arc::new(finalizer);
        RawEffect::suspend(move || match scope.add_finalizer_now(Arc::clone(&finalizer)) {
            Ok(key) => RawEffect::once(RawExit::Success(RawValue::owned(Some(key)))),
            Err(closed) => {
                finalizer(&closed).uninterruptible().map(|_| RawValue::owned(None::<FinalizerKey>))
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
    #[must_use]
    pub fn close(&self, exit: RawExit) -> RawEffect {
        let scope = self.clone();
        let exit = Arc::new(ErasedExit::of(&exit));
        RawEffect::suspend(move || {
            let Some(finalizers) = scope.mark_closed(&exit) else {
                return RawEffect::unit();
            };
            run_finalizers(finalizers, Arc::clone(&exit), scope.strategy())
        })
        .uninterruptible()
    }

    /// Opens a child scope that closes when this one does, succeeding with it (a `RawScope`). The
    /// child uses `strategy`, or this scope's strategy when `None`.
    #[must_use]
    pub fn fork(&self, strategy: Option<ExecutionStrategy>) -> RawEffect {
        let parent = self.clone();
        RawEffect::suspend(move || {
            let child = Self::new(strategy.unwrap_or(parent.strategy()));
            let closing = child.clone();
            let stop: ExitFn = Arc::new(move |exit| closing.close(exit.erased()));
            match parent.add_finalizer_now(stop) {
                Ok(key) => {
                    lock(&child.inner.state).parent = Some((Arc::downgrade(&parent.inner), key));
                    RawEffect::once(RawExit::Success(RawValue::owned(child)))
                }
                Err(closed) => child.close(closed).map(move |_| RawValue::owned(child.clone())),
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

fn run_finalizers(
    finalizers: Vec<ExitFn>,
    exit: Arc<ErasedExit>,
    strategy: ExecutionStrategy,
) -> RawEffect {
    let failures = Arc::new(Mutex::new(RawCause::empty()));
    let guarded = finalizers.into_iter().map(|finalizer| {
        let (exit, failures) = (Arc::clone(&exit), Arc::clone(&failures));
        RawEffect::suspend(move || finalizer(&exit.to_exit())).catch_cause(move |cause| {
            let mut failures = lock(&failures);
            *failures = mem::take(&mut *failures).combine(cause);
            RawEffect::unit()
        })
    });
    let all = match strategy {
        ExecutionStrategy::Sequential => guarded.fold(RawEffect::unit(), RawEffect::zip_right),
        ExecutionStrategy::Parallel => RawEffect::all(guarded.collect(), Concurrency::Unbounded),
        ExecutionStrategy::ParallelN(limit) => {
            RawEffect::all(guarded.collect(), Concurrency::Bounded(limit))
        }
    };
    all.zip_right(RawEffect::suspend(move || {
        let failures = mem::take(&mut *lock(&failures));
        if failures.is_empty() {
            RawEffect::unit()
        } else {
            RawEffect::once(RawExit::Failure(failures))
        }
    }))
}

impl fmt::Debug for RawScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("RawScope")
            .field("strategy", &self.inner.strategy)
            .field("finalizers", &state.finalizers.len())
            .field("closed", &state.closed.is_some())
            .finish()
    }
}
