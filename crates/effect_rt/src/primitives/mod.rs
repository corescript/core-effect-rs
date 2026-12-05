//! Concurrency primitives, erased: every wait, wake-up, and hand-over the typed primitives of
//! `effect_std` rely on.

mod deferred;
mod latch;
mod partitioned;
mod pubsub;
mod queue;
mod semaphore;
mod wait;

pub use deferred::Deferred;
pub use latch::Latch;
pub use partitioned::PartitionedSemaphore;
pub use pubsub::{PubSub, Subscription};
pub use queue::{Queue, QueueStrategy};
pub use semaphore::Semaphore;
