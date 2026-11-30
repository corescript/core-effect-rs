//! Concurrency primitives, erased: every wait, wake-up, and hand-over the typed primitives of
//! `effect_std` rely on.

mod deferred;
mod latch;
mod partitioned;
mod pubsub;
mod queue;
mod semaphore;
mod wait;

pub use deferred::RawDeferred;
pub use latch::RawLatch;
pub use partitioned::RawPartitionedSemaphore;
pub use pubsub::{RawPubSub, RawSubscription};
pub use queue::{QueueStrategy, RawQueue};
pub use semaphore::RawSemaphore;
