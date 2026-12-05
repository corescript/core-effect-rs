use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use crate::cause::Cause;
use crate::concurrency::Concurrency;
use crate::context::Context;
use crate::defect::Defect;
use crate::effect::{AsyncStart, Effect};
use crate::exit::Exit;
use crate::scope::{ExecutionStrategy, Scope};
use crate::sync::lock;
use crate::value::Value;

type Build = Arc<dyn Fn(&MemoMap, &Scope) -> Effect + Send + Sync>;
type Outcome = Result<Context, Cause>;

/// Identifies a layer; clones of a layer share it, so a memo map builds them once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerId(u64);

impl LayerId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A recipe for a [`Context`] of services, built with an effect whose resources live in a
/// scope.
///
/// Within one [`MemoMap`], a layer builds once however many dependents share it; its resources
/// are released when the scope of its last dependent closes. A [`Layer::fresh`] layer builds
/// anew each time.
#[derive(Clone)]
#[must_use = "a layer does nothing until it is built"]
pub struct Layer {
    id: LayerId,
    fresh: bool,
    build: Build,
}

impl Layer {
    /// A layer whose context `build` produces, given the memo map and the scope its resources
    /// belong to. The effect must succeed with a [`Context`].
    pub fn new(build: impl Fn(&MemoMap, &Scope) -> Effect + Send + Sync + 'static) -> Self {
        Self { id: LayerId::next(), fresh: false, build: Arc::new(build) }
    }

    /// A layer providing `context`.
    pub fn succeed(context: Context) -> Self {
        Self::new(move |_, _| Effect::once(Exit::Success(Value::owned(context.clone()))))
    }

    /// The layer's identity.
    #[must_use]
    pub fn id(&self) -> LayerId {
        self.id
    }

    /// The same layer, built anew wherever it is used instead of shared through the memo map.
    pub fn fresh(self) -> Self {
        Self { id: LayerId::next(), fresh: true, build: self.build }
    }

    /// A layer that builds `dependency`, then this layer with the dependency's services
    /// provided; it outputs only this layer's services.
    pub fn provide(self, dependency: Layer) -> Self {
        Self::new(move |memo, scope| {
            let (this, memo, scope) = (self.clone(), memo.clone(), scope.clone());
            dependency.build(&memo, &scope).flat_map(move |provided| {
                match provided.take::<Context>() {
                    Ok(provided) => this.build(&memo, &scope).provide_context(provided),
                    Err(defect) => Effect::die(defect),
                }
            })
        })
    }

    /// A layer that builds every layer in order and outputs all their services; later layers win
    /// where two provide the same service.
    pub fn merge_all(layers: impl IntoIterator<Item = Layer>) -> Self {
        let layers: Vec<Layer> = layers.into_iter().collect();
        Self::new(move |memo, scope| {
            let builds = layers.iter().map(|layer| layer.build(memo, scope));
            Effect::all(builds, Concurrency::Sequential).flat_map(merge_contexts)
        })
    }

    /// Builds the layer: through `memo` unless it is fresh, with its resources in `scope`.
    pub fn build(&self, memo: &MemoMap, scope: &Scope) -> Effect {
        if self.fresh {
            return (self.build)(memo, scope);
        }
        let (layer, memo, scope) = (self.clone(), memo.clone(), scope.clone());
        Effect::suspend(move || memo.get_or_build(&layer, &scope))
    }
}

fn merge_contexts(contexts: Value) -> Effect {
    match contexts.take::<Vec<Value>>() {
        Ok(contexts) => {
            let mut merged = Context::empty();
            for context in contexts {
                match context.take::<Context>() {
                    Ok(context) => merged = merged.merge(&context),
                    Err(defect) => return Effect::die(defect),
                }
            }
            Effect::once(Exit::Success(Value::owned(merged)))
        }
        Err(defect) => Effect::die(defect),
    }
}

impl fmt::Debug for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Layer")
            .field("id", &self.id)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

struct Entry {
    scope: Scope,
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
    pub fn contains(&self, layer: &Layer) -> bool {
        lock(&self.entries).contains_key(&layer.id)
    }

    fn get_or_build(&self, layer: &Layer, scope: &Scope) -> Effect {
        let (entry, first) = {
            let mut entries = lock(&self.entries);
            match entries.get(&layer.id) {
                Some(entry) => {
                    *lock(&entry.observers) += 1;
                    (Arc::clone(entry), false)
                }
                None => {
                    let entry = Arc::new(Entry {
                        scope: Scope::new(ExecutionStrategy::Sequential),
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
    ) -> impl Fn(&Exit) -> Effect + Send + Sync + 'static {
        let (entries, entry) = (Arc::clone(&self.entries), Arc::clone(entry));
        move |exit| {
            let mut observers = lock(&entry.observers);
            *observers = observers.saturating_sub(1);
            if *observers > 0 {
                return Effect::unit();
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

fn build_entry(layer: &Layer, memo: &MemoMap, entry: &Arc<Entry>) -> Effect {
    let recorded = Arc::clone(entry);
    (layer.build)(memo, &entry.scope).on_exit(move |exit| {
        let outcome = match exit {
            Exit::Success(value) => value.downcast_ref::<Context>().cloned().ok_or_else(|| {
                Cause::die(Defect::new("a layer built something other than a context"))
            }),
            Exit::Failure(cause) => Err(cause.clone()),
        };
        recorded.outcome.send_replace(Some(outcome));
        Effect::unit()
    })
}

fn await_entry(entry: &Arc<Entry>) -> Effect {
    let entry = Arc::clone(entry);
    Effect::async_with(move |_| {
        let mut outcome = entry.outcome.subscribe();
        AsyncStart::new(async move {
            match outcome.wait_for(Option::is_some).await.map(|outcome| outcome.clone()) {
                Ok(Some(Ok(context))) => Exit::Success(Value::owned(context)),
                Ok(Some(Err(cause))) => Exit::Failure(cause),
                Ok(None) | Err(_) => {
                    Exit::die(Defect::new("a shared layer stopped building without a result"))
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
