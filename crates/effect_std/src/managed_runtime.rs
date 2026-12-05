use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use effect_rt::{
    AsyncInRunSyncDefect, AsyncStart, Cause as RawCause, Context as RawContext, Defect,
    Effect as RawEffect, ExecutionStrategy, Exit as RawExit, Layer as RawLayer, MemoMap,
    Scope as RawScope,
};
use tokio::sync::OnceCell;

use crate::cause::Cause;
use crate::convert::{cause_from_shared_raw, exit_from_raw};
use crate::effect::{Effect, RunError, reject_failures};
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::layer::Layer;
use crate::references::CURRENT_MEMO_MAP;
use crate::{Effectful, Unscoped};

type Built = Result<RawContext, RawCause>;

struct Shared {
    layer: RawLayer,
    memo: MemoMap,
    scope: RawScope,
    built: OnceCell<Built>,
    disposed: AtomicBool,
}

/// Runs effects that require the environment `Out` with services built once from a layer.
///
/// The layer builds lazily, on the first run, once however many runs start concurrently; its
/// services are shared by every run until [`ManagedRuntime::dispose`] closes its scope, which
/// releases the layer's resources in reverse order. A layer that fails to build fails every run
/// with [`RunError::Layer`]. Clones share the same runtime.
pub struct ManagedRuntime<Out, LayerE = Infallible> {
    shared: Arc<Shared>,
    _marker: PhantomData<fn() -> (Out, LayerE)>,
}

impl<Out, LayerE> ManagedRuntime<Out, LayerE>
where
    Out: 'static,
    LayerE: Clone + Send + Sync + 'static,
{
    /// A runtime for the services `layer` builds.
    #[must_use]
    pub fn new(layer: Layer<Out, LayerE>) -> Self {
        Self::with_memo_map(layer, MemoMap::new())
    }

    /// A runtime building `layer` through `memo`, sharing layers with whoever else uses it.
    #[must_use]
    pub fn with_memo_map(layer: Layer<Out, LayerE>, memo: MemoMap) -> Self {
        let shared = Shared {
            layer: layer.into_raw(),
            memo,
            scope: RawScope::new(ExecutionStrategy::Sequential),
            built: OnceCell::new(),
            disposed: AtomicBool::new(false),
        };
        Self { shared: Arc::new(shared), _marker: PhantomData }
    }

    fn build_effect(&self) -> RawEffect {
        let context =
            RawContext::empty().insert(CURRENT_MEMO_MAP, Arc::new(self.shared.memo.clone()));
        self.shared.layer.build(&self.shared.memo, &self.shared.scope).provide_context(context)
    }

    async fn services(&self) -> Built {
        if self.shared.disposed.load(Ordering::Acquire) {
            return Err(disposed());
        }
        let built = self.shared.built.get_or_init(|| async {
            built(effect_rt::run(self.build_effect(), RawContext::empty()).await)
        });
        built.await.clone()
    }

    fn services_sync(&self) -> Built {
        if self.shared.disposed.load(Ordering::Acquire) {
            return Err(disposed());
        }
        if let Some(built) = self.shared.built.get() {
            return built.clone();
        }
        let outcome = built(effect_rt::run_sync(self.build_effect(), RawContext::empty()));
        if outcome.as_ref().is_err_and(|cause| cause.reasons().iter().any(is_async_in_run_sync)) {
            return outcome;
        }
        self.shared.built.set(outcome.clone()).map_or_else(|_| self.services_sync(), |()| outcome)
    }

    /// Runs `effect` with the runtime's services and completes with its value.
    ///
    /// # Errors
    ///
    /// Returns [`RunError::Layer`] when the layer failed to build, and otherwise what
    /// [`Effect::run`] returns.
    pub async fn run<Eff: Effectful<Requirements = Out, Scope = Unscoped>>(
        &self,
        effect: Eff,
    ) -> Result<Eff::Success, RunError<Eff::Failure, LayerE>> {
        match self.run_exit(effect).await {
            Ok(exit) => exit.into_result().map_err(RunError::from_cause),
            Err(cause) => Err(RunError::Layer(cause)),
        }
    }

    /// Runs `effect` with the runtime's services and completes with its [`Exit`].
    ///
    /// # Errors
    ///
    /// Returns the layer's cause when it failed to build.
    pub async fn run_exit<Eff: Effectful<Requirements = Out, Scope = Unscoped>>(
        &self,
        effect: Eff,
    ) -> Result<Exit<Eff::Success, Eff::Failure>, Cause<LayerE>> {
        let services = self.services().await.map_err(cause_from_shared_raw::<LayerE>)?;
        Ok(exit_from_raw(effect_rt::run(effect.into_raw(), services).await))
    }

    /// Starts `effect` on a new fiber with the runtime's services, without waiting. A layer
    /// failure ends the fiber with its cause, typed failures turned into defects.
    pub fn run_fork<Eff: Effectful<Requirements = Out, Scope = Unscoped>>(
        &self,
        effect: Eff,
    ) -> Fiber<Eff::Success, Eff::Failure> {
        let (runtime, body) = (self.clone(), effect.into_raw());
        let with_services = RawEffect::async_with(move |_| {
            let runtime = runtime.clone();
            AsyncStart::new(async move {
                match runtime.services().await {
                    Ok(services) => RawExit::Success(effect_rt::Value::owned(services)),
                    Err(cause) => RawExit::Failure(crate::convert::cause_to_raw(
                        reject_failures::<LayerE, ()>(cause_from_shared_raw(cause)),
                    )),
                }
            })
        })
        .flat_map(move |services| match services.take::<RawContext>() {
            Ok(services) => body.clone().provide_context(services),
            Err(defect) => RawEffect::die(defect),
        });
        Fiber::from_raw(effect_rt::run_fork(with_services, RawContext::empty()))
    }

    /// Runs `effect` on the calling thread with the runtime's services, building them on the
    /// calling thread if no run has.
    ///
    /// # Errors
    ///
    /// As [`ManagedRuntime::run`]; an asynchronous operation, in the effect or in building the
    /// layer, is a defect.
    pub fn run_sync<Eff: Effectful<Requirements = Out, Scope = Unscoped>>(
        &self,
        effect: Eff,
    ) -> Result<Eff::Success, RunError<Eff::Failure, LayerE>> {
        match self.run_sync_exit(effect) {
            Ok(exit) => exit.into_result().map_err(RunError::from_cause),
            Err(cause) => Err(RunError::Layer(cause)),
        }
    }

    /// Runs `effect` on the calling thread with the runtime's services, returning its [`Exit`].
    ///
    /// # Errors
    ///
    /// Returns the layer's cause when it failed to build.
    pub fn run_sync_exit<Eff: Effectful<Requirements = Out, Scope = Unscoped>>(
        &self,
        effect: Eff,
    ) -> Result<Exit<Eff::Success, Eff::Failure>, Cause<LayerE>> {
        let services = self.services_sync().map_err(cause_from_shared_raw::<LayerE>)?;
        Ok(exit_from_raw(effect_rt::run_sync(effect.into_raw(), services)))
    }

    /// Closes the runtime's scope, releasing the layer's resources in reverse order, after any
    /// build in flight has finished. Later runs fail with [`RunError::Layer`].
    pub async fn dispose(&self) {
        // Finalizer failures have no caller to report to; the scope still runs every finalizer.
        drop(
            effect_rt::run(
                self.dispose_effect::<Infallible, crate::NoRequirements>().into_raw(),
                RawContext::empty(),
            )
            .await,
        );
    }

    /// An effect that disposes the runtime, as [`ManagedRuntime::dispose`] does.
    pub fn dispose_effect<E: Send + Sync + 'static, R: 'static>(&self) -> Effect<(), E, R> {
        let (waiting, closing) = (Arc::clone(&self.shared), Arc::clone(&self.shared));
        let settled = Effect::from_future(move || {
            let shared = Arc::clone(&waiting);
            async move {
                shared.disposed.store(true, Ordering::Release);
                // A build in flight finishes first, so what it acquires lands in the scope this
                // closes; without one, the cell records the disposal and no build starts.
                shared.built.get_or_init(|| async { Err(disposed()) }).await;
            }
        });
        let close = Effect::from_raw_unchecked(RawEffect::suspend(move || {
            closing.scope.close(RawExit::unit())
        }));
        settled.zip_right(close).uninterruptible()
    }
}

fn disposed() -> RawCause {
    RawCause::die(Defect::new("the runtime was disposed"))
}

fn built(exit: RawExit) -> Built {
    match exit {
        RawExit::Success(value) => value.take::<RawContext>().map_err(RawCause::die),
        RawExit::Failure(cause) => Err(cause),
    }
}

fn is_async_in_run_sync(reason: &effect_rt::Reason) -> bool {
    matches!(reason, effect_rt::Reason::Die(defect) if defect.payload::<AsyncInRunSyncDefect>().is_some())
}

impl<Out, LayerE> Clone for ManagedRuntime<Out, LayerE> {
    fn clone(&self) -> Self {
        Self { shared: Arc::clone(&self.shared), _marker: PhantomData }
    }
}

impl<Out, LayerE> fmt::Debug for ManagedRuntime<Out, LayerE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedRuntime")
            .field("built", &self.shared.built.initialized())
            .field("disposed", &self.shared.disposed.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}
