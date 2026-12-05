use std::convert::Infallible;
use std::error::Error;
use std::fmt;

use effect_rt::Context as RawContext;

use crate::cause::Cause;
use crate::context::Context;
use crate::convert::exit_from_raw;
use crate::effect::Effect;
use crate::exit::Exit;
use crate::fiber::Fiber;
use crate::requirements::NoRequirements;

/// Why running an effect did not produce its value.
///
/// `LayerE` is the failure type of a runtime's layer; plain [`Effect::run`] never builds one.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum RunError<E, LayerE = Infallible> {
    /// The effect failed with this typed error.
    Fail(E),
    /// The effect was interrupted.
    Interrupted,
    /// The effect died; the cause holds the defects and anything else that went wrong.
    Defect(Cause<E>),
    /// Building the runtime's layer failed with this cause.
    Layer(Cause<LayerE>),
}

impl<E, LayerE> RunError<E, LayerE> {
    /// Classifies a failure cause: any defect makes it a [`RunError::Defect`], otherwise the
    /// first typed failure a [`RunError::Fail`], otherwise interruption.
    pub(crate) fn from_cause(cause: Cause<E>) -> Self {
        if cause.has_defect() || cause.is_empty() {
            return Self::Defect(cause);
        }
        match cause.into_error() {
            Ok(error) => Self::Fail(error),
            Err(_) => Self::Interrupted,
        }
    }
}

impl<E: fmt::Debug, LayerE: fmt::Debug> fmt::Display for RunError<E, LayerE> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fail(error) => write!(f, "the effect failed: {error:?}"),
            Self::Interrupted => f.write_str("the effect was interrupted"),
            Self::Defect(cause) => write!(f, "the effect died: {cause}"),
            Self::Layer(cause) => write!(f, "building the runtime's layer failed: {cause}"),
        }
    }
}

impl<E: Error + 'static, LayerE: Error + 'static> Error for RunError<E, LayerE> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Fail(error) => Some(error),
            Self::Defect(cause) => Some(cause),
            Self::Layer(cause) => Some(cause),
            Self::Interrupted => None,
        }
    }
}

impl<A, E> Effect<A, E, NoRequirements>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
{
    /// Runs the effect on a new fiber and completes with its value.
    ///
    /// The fiber starts when the future is first polled, on the Tokio runtime polling it.
    /// Dropping the future first interrupts the fiber, which still runs its finalizers.
    ///
    /// # Errors
    ///
    /// Returns [`RunError::Fail`] for a typed failure, [`RunError::Interrupted`] for interruption,
    /// and [`RunError::Defect`] for a defect.
    pub async fn run(self) -> Result<A, RunError<E>> {
        self.run_exit().await.into_result().map_err(RunError::from_cause)
    }

    /// Runs the effect on a new fiber and completes with its [`Exit`].
    pub async fn run_exit(self) -> Exit<A, E> {
        self.run_exit_with(Context::empty()).await
    }

    /// Starts the effect on a new fiber without waiting for it.
    ///
    /// The fiber runs on the Tokio runtime of the caller; outside one, it has already died.
    pub fn run_fork(self) -> Fiber<A, E> {
        self.run_fork_with(Context::empty())
    }

    /// Runs the effect on the calling thread without a Tokio runtime.
    ///
    /// # Errors
    ///
    /// As [`Effect::run`]; an asynchronous operation is a defect.
    pub fn run_sync(self) -> Result<A, RunError<E>> {
        self.run_sync_exit().into_result().map_err(RunError::from_cause)
    }

    /// Runs the effect on the calling thread without a Tokio runtime, returning its [`Exit`].
    pub fn run_sync_exit(self) -> Exit<A, E> {
        exit_from_raw(effect_rt::run_sync(self.raw, RawContext::empty()))
    }
}

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs the effect on a new fiber whose context starts as `context`, and completes with its
    /// value. The context provides the effect's requirements, and its references apply to the
    /// fiber itself, such as the scheduler it runs on.
    ///
    /// # Errors
    ///
    /// As [`Effect::run`].
    pub async fn run_with(self, context: Context<R>) -> Result<A, RunError<E>> {
        self.run_exit_with(context).await.into_result().map_err(RunError::from_cause)
    }

    /// Runs the effect on a new fiber whose context starts as `context`, and completes with its
    /// [`Exit`].
    pub async fn run_exit_with(self, context: Context<R>) -> Exit<A, E> {
        exit_from_raw(effect_rt::run(self.raw, context.into_raw()).await)
    }

    /// Starts the effect on a new fiber whose context starts as `context`, without waiting for
    /// it.
    pub fn run_fork_with(self, context: Context<R>) -> Fiber<A, E> {
        Fiber::from_raw(effect_rt::run_fork(self.raw, context.into_raw()))
    }
}
