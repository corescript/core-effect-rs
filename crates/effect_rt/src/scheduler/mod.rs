mod fifo;

use std::fmt;

use tokio::runtime::Handle;

use crate::defect::Defect;
use crate::sync::BoxFuture;

pub use fifo::{FifoDriver, FifoScheduler, NeverIdle, UntilIdle};

/// Where fibers run: starts fiber tasks and yields between them.
///
/// The running fiber's scheduler is the `effect/Scheduler` reference
/// ([`references::SCHEDULER`](crate::references::SCHEDULER)); [`TokioScheduler`] is the default.
pub trait Scheduler: Send + Sync + 'static {
    /// Starts `task` concurrently with the caller.
    ///
    /// # Errors
    ///
    /// Returns a defect when the scheduler cannot start tasks, such as outside a Tokio runtime.
    fn spawn(&self, task: BoxFuture<()>) -> Result<(), Defect>;

    /// Lets other tasks run before the caller continues.
    fn yield_now(&self) -> BoxFuture<()> {
        Box::pin(tokio::task::yield_now())
    }
}

/// Runs fibers as tasks on a Tokio runtime: the one running the caller, or a given one.
#[derive(Clone, Default)]
pub struct TokioScheduler {
    handle: Option<Handle>,
}

impl TokioScheduler {
    /// Spawns on whichever Tokio runtime runs the fiber that forks.
    #[must_use]
    pub fn current() -> Self {
        Self { handle: None }
    }

    /// Spawns on the runtime behind `handle`.
    #[must_use]
    pub fn with_handle(handle: Handle) -> Self {
        Self { handle: Some(handle) }
    }
}

impl Scheduler for TokioScheduler {
    fn spawn(&self, task: BoxFuture<()>) -> Result<(), Defect> {
        let handle = match &self.handle {
            Some(handle) => handle.clone(),
            None => Handle::try_current()
                .map_err(|_| Defect::new("fibers need a Tokio runtime to run on"))?,
        };
        drop(handle.spawn(task));
        Ok(())
    }
}

impl fmt::Debug for TokioScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokioScheduler").field("explicit_handle", &self.handle.is_some()).finish()
    }
}
