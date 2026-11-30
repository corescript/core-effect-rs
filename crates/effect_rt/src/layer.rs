use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::cause::RawCause;
use crate::concurrency::Concurrency;
use crate::context::RawContext;
use crate::defect::Defect;
use crate::effect::{AsyncStart, RawEffect};
use crate::exit::RawExit;
use crate::scope::{ExecutionStrategy, RawScope};
use crate::sync::lock;
use crate::value::RawValue;

type Build = Arc<dyn Fn(&MemoMap, &RawScope) -> RawEffect + Send + Sync>;
type Outcome = Result<RawContext, RawCause>;

/// Identifies a layer; clones of a layer share it, so a memo map builds them once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerId(u64);

impl LayerId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A recipe for a [`RawContext`] of services, built with an effect whose resources live in a
/// scope.
///
/// Within one [`MemoMap`], a layer builds once however many dependents share it; its resources
/// are released when the scope of its last dependent closes. A [`RawLayer::fresh`] layer builds
/// anew each time.
#[derive(Clone)]
pub struct RawLayer {
    id: LayerId,
    fresh: bool,
    build: Build,
}

impl RawLayer {
    /// A layer whose context `build` produces, given the memo map and the scope its resources
    /// belong to. The effect must succeed with a [`RawContext`].
    #[must_use]
    pub fn new(build: impl Fn(&MemoMap, &RawScope) -> RawEffect + Send + Sync + 'static) -> Self {
        Self { id: LayerId::next(), fresh: false, build: Arc::new(build) }
    }

    /// A layer providing `context`.
    #[must_use]
    pub fn succeed(context: RawContext) -> Self {
        Self::new(move |_, _| RawEffect::once(RawExit::Success(RawValue::owned(context.clone()))))
    }

    /// The layer's identity.
    #[must_use]
    pub fn id(&self) -> LayerId {
        self.id
    }

    /// The same layer, built anew wherever it is used instead of shared through the memo map.
    #[must_use]
    pub fn fresh(self) -> Self {
        Self { id: LayerId::next(), fresh: true, build: self.build }
    }

    /// A layer that builds `dependency`, then this layer with the dependency's services
    /// provided; it outputs only this layer's services.
    #[must_use]
    pub fn provide(self, dependency: RawLayer) -> Self {
        Self::new(move |memo, scope| {
            let (this, memo, scope) = (self.clone(), memo.clone(), scope.clone());
            dependency.build(&memo, &scope).flat_map(move |provided| {
                match provided.take::<RawContext>() {
                    Ok(provided) => this.build(&memo, &scope).provide_context(provided),
                    Err(defect) => RawEffect::die(defect),
                }
            })
        })
    }

    /// A layer that builds every layer in order and outputs all their services; later layers win
    /// where two provide the same service.
    #[must_use]
    pub fn merge_all(layers: Vec<RawLayer>) -> Self {
        Self::new(move |memo, scope| {
            let builds = layers.iter().map(|layer| layer.build(memo, scope)).collect();
            RawEffect::all(builds, Concurrency::Sequential).flat_map(merge_contexts)
        })
    }

    /// Builds the layer: through `memo` unless it is fresh, with its resources in `scope`.
    #[must_use]
    pub fn build(&self, memo: &MemoMap, scope: &RawScope) -> RawEffect {
        if self.fresh {
            return (self.build)(memo, scope);
        }
        let (layer, memo, scope) = (self.clone(), memo.clone(), scope.clone());
        RawEffect::suspend(move || memo.get_or_build(&layer, &scope))
    }
}

fn merge_contexts(contexts: RawValue) -> RawEffect {
    match contexts.take::<Vec<RawValue>>() {
        Ok(contexts) => {
            let mut merged = RawContext::empty();
            for context in contexts {
                match context.take::<RawContext>() {
                    Ok(context) => merged = merged.merge(&context),
                    Err(defect) => return RawEffect::die(defect),
                }
            }
            RawEffect::once(RawExit::Success(RawValue::owned(merged)))
        }
        Err(defect) => RawEffect::die(defect),
    }
}

impl fmt::Debug for RawLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawLayer")
            .field("id", &self.id)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

struct Entry {
    scope: RawScope,
    observers: Mutex<usize>,
    outcome: watch::Sender<Option<Outcome>>,
}

/// The layers built so far and their shared results, so each layer builds once per map.
///
/// Every use of a memoized layer counts as an observer and adds a finalizer to the user's scope;
/// the layer's own scope closes, releasing its resources, when the last observer's scope does.
#[derive(Clone, Default)]
pub struct MemoMap {
    entries: Arc<Mutex<HashMap<LayerId, Arc<Entry>>>>,
}

impl MemoMap {
    /// An empty memo map.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `layer` is built, or being built, in this map.
    #[must_use]
    pub fn contains(&self, layer: &RawLayer) -> bool {
        lock(&self.entries).contains_key(&layer.id)
    }

    fn get_or_build(&self, layer: &RawLayer, scope: &RawScope) -> RawEffect {
        let (entry, first) = {
            let mut entries = lock(&self.entries);
            match entries.get(&layer.id) {
                Some(entry) => {
                    *lock(&entry.observers) += 1;
                    (Arc::clone(entry), false)
                }
                None => {
                    let entry = Arc::new(Entry {
                        scope: RawScope::new(ExecutionStrategy::Sequential),
                        observers: Mutex::new(1),
                        outcome: watch::channel(None).0,
                    });
                    entries.insert(layer.id, Arc::clone(&entry));
                    (entry, true)
                }
            }
        };
        let release = self.release(layer.id, &entry);
        let result = if first { build_entry(layer, self, &entry) } else { await_entry(&entry) };
        scope.add_finalizer(release).zip_right(result)
    }

    fn release(
        &self,
        id: LayerId,
        entry: &Arc<Entry>,
    ) -> impl Fn(&RawExit) -> RawEffect + Send + Sync + 'static {
        let (entries, entry) = (Arc::clone(&self.entries), Arc::clone(entry));
        move |exit| {
            let mut observers = lock(&entry.observers);
            *observers = observers.saturating_sub(1);
            if *observers > 0 {
                return RawEffect::unit();
            }
            drop(observers);
            let mut map = lock(&entries);
            if map.get(&id).is_some_and(|current| Arc::ptr_eq(current, &entry)) {
                map.remove(&id);
            }
            drop(map);
            entry.scope.close(exit.erased())
        }
    }
}

fn build_entry(layer: &RawLayer, memo: &MemoMap, entry: &Arc<Entry>) -> RawEffect {
    let recorded = Arc::clone(entry);
    (layer.build)(memo, &entry.scope).on_exit(move |exit| {
        let outcome = match exit {
            RawExit::Success(value) => {
                value.downcast_ref::<RawContext>().cloned().ok_or_else(|| {
                    RawCause::die(Defect::new("a layer built something other than a context"))
                })
            }
            RawExit::Failure(cause) => Err(cause.clone()),
        };
        recorded.outcome.send_replace(Some(outcome));
        RawEffect::unit()
    })
}

fn await_entry(entry: &Arc<Entry>) -> RawEffect {
    let entry = Arc::clone(entry);
    RawEffect::async_with(move |_| {
        let mut outcome = entry.outcome.subscribe();
        AsyncStart::new(async move {
            match outcome.wait_for(Option::is_some).await.map(|outcome| outcome.clone()) {
                Ok(Some(Ok(context))) => RawExit::Success(RawValue::owned(context)),
                Ok(Some(Err(cause))) => RawExit::Failure(cause),
                Ok(None) | Err(_) => {
                    RawExit::die(Defect::new("a shared layer stopped building without a result"))
                }
            }
        })
    })
}

impl fmt::Debug for MemoMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoMap").field("layers", &lock(&self.entries).len()).finish()
    }
}
