//! Small helpers every runtime module shares: poison-tolerant locks and panic capture.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use crate::defect::Defect;
use crate::exit::RawExit;

/// A boxed, sendable future, the shape the runtime stores and spawns.
pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Locks `mutex`, ignoring poisoning: the runtime never calls user code while holding a lock, so
/// a poisoned lock still guards consistent data.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs user code, turning a panic into a defect.
pub(crate) fn catch<T>(user_code: impl FnOnce() -> T) -> Result<T, Defect> {
    catch_unwind(AssertUnwindSafe(user_code)).map_err(|panic| Defect::from_panic(&*panic))
}

/// Polls a user future, turning a panic during any poll into a defect exit.
pub(crate) struct CatchUnwind {
    future: BoxFuture<RawExit>,
}

impl CatchUnwind {
    pub(crate) fn new(future: BoxFuture<RawExit>) -> Self {
        Self { future }
    }
}

impl Future for CatchUnwind {
    type Output = RawExit;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<RawExit> {
        let future = &mut self.future;
        match catch(|| future.as_mut().poll(cx)) {
            Ok(poll) => poll,
            Err(defect) => Poll::Ready(RawExit::die(defect)),
        }
    }
}
