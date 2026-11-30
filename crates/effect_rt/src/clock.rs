use std::time::{Duration, SystemTime};

use crate::effect::{AsyncStart, RawEffect};
use crate::exit::RawExit;
use crate::references;
use crate::sync::BoxFuture;

/// The source of time effects read and sleep on.
///
/// The running fiber's clock is the `effect/Clock` reference
/// ([`references::CLOCK`](crate::references::CLOCK)); [`LiveClock`] is the default, and a test
/// clock replaces it to control time.
pub trait Clock: Send + Sync + 'static {
    /// The current time.
    fn now(&self) -> SystemTime;

    /// Completes once `duration` has passed on this clock.
    fn sleep(&self, duration: Duration) -> BoxFuture<()>;
}

/// The system's wall clock, sleeping with Tokio timers.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveClock;

impl Clock for LiveClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

impl RawEffect {
    /// Suspends the fiber for `duration` on its clock.
    #[must_use]
    pub fn sleep(duration: Duration) -> Self {
        Self::async_with(move |fiber| {
            let sleeping = references::clock(&fiber.context()).sleep(duration);
            AsyncStart::new(async move {
                sleeping.await;
                RawExit::unit()
            })
        })
    }
}
