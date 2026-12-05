use crate::convert::exit_from_raw;
use crate::{Context, Effectful, Exit, NoRequirements, RunError, Unscoped};

/// An isolated FIFO executor on a dedicated named OS thread.
///
/// Dropping a run future cooperatively interrupts its fiber, allowing uninterruptible cleanup
/// to finish. Clones share one worker; dropping the last clone requests shutdown.
#[derive(Debug, Clone)]
pub struct Worker {
    raw: effect_rt::Worker,
}

impl Worker {
    /// Starts a worker with a single-threaded Tokio runtime.
    ///
    /// # Errors
    /// Returns an I/O error if the thread or Tokio runtime cannot be created.
    pub fn new(label: impl Into<String>) -> std::io::Result<Self> {
        effect_rt::Worker::new(label).map(|raw| Self { raw })
    }

    /// The OS thread's name.
    #[must_use]
    pub fn label(&self) -> &str {
        self.raw.label()
    }

    /// Runs a fully provided computation on the worker.
    ///
    /// # Errors
    /// Returns the typed failure, interruption, or defects as [`RunError`].
    pub async fn run<Eff>(&self, effect: Eff) -> Result<Eff::Success, RunError<Eff::Failure>>
    where
        Eff: Effectful<Requirements = NoRequirements, Scope = Unscoped>,
    {
        self.run_with(effect, Context::empty()).await
    }

    /// Runs a fully provided computation, preserving its complete exit.
    pub async fn run_exit<Eff>(&self, effect: Eff) -> Exit<Eff::Success, Eff::Failure>
    where
        Eff: Effectful<Requirements = NoRequirements, Scope = Unscoped>,
    {
        self.run_exit_with(effect, Context::empty()).await
    }

    /// Runs with explicit services and fiber references on the worker's scheduler.
    ///
    /// # Errors
    /// Returns the typed failure, interruption, or defects as [`RunError`].
    pub async fn run_with<Eff>(
        &self,
        effect: Eff,
        context: Context<Eff::Requirements>,
    ) -> Result<Eff::Success, RunError<Eff::Failure>>
    where
        Eff: Effectful<Scope = Unscoped>,
    {
        self.run_exit_with(effect, context).await.into_result().map_err(RunError::from_cause)
    }

    /// Runs with explicit services, preserving the complete exit.
    pub async fn run_exit_with<Eff>(
        &self,
        effect: Eff,
        context: Context<Eff::Requirements>,
    ) -> Exit<Eff::Success, Eff::Failure>
    where
        Eff: Effectful<Scope = Unscoped>,
    {
        exit_from_raw(self.raw.run(effect.into_raw(), context.into_raw()).await)
    }

    /// Stops admission and interrupts active work, preserving cleanup.
    ///
    /// External callers all wait for the same completed thread join without blocking their
    /// executor. On this worker's own thread, requests shutdown and returns without self-joining.
    pub async fn shutdown(&self) {
        self.raw.shutdown().await;
    }

    /// Transfers the shared worker handle to the runtime boundary.
    #[must_use]
    pub fn into_raw(self) -> effect_rt::Worker {
        self.raw
    }

    /// Borrows the runtime worker handle.
    #[must_use]
    pub fn as_raw(&self) -> &effect_rt::Worker {
        &self.raw
    }
}
