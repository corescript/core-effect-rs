//! The packaged concurrency primitives, used the way a downstream crate would.

use std::convert::Infallible;

use effect_std::{
    Cause, Deferred, Dequeue, Effect, Enqueue, Latch, PubSub, Queue, QueueError, QueueStrategy,
    Ref, RunError, ScopedEffect, Semaphore, Subscription, SynchronizedRef,
};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn primitives_cross_threads() {
    assert_send_sync::<Ref<String>>();
    assert_send_sync::<SynchronizedRef<String>>();
    assert_send_sync::<Deferred<String, String>>();
    assert_send_sync::<Queue<String, String>>();
    assert_send_sync::<PubSub<String>>();
    assert_send_sync::<Subscription<String>>();
    assert_send_sync::<Semaphore>();
    assert_send_sync::<Latch>();
}

#[tokio::test]
async fn a_queue_delivers_its_items_then_reports_its_end() {
    let program: Effect<(Vec<u32>, bool), QueueError<String>> = Effect::generator(|y| async move {
        let queue: Queue<u32, String> = y.run(Queue::make(4, QueueStrategy::Suspend)).await;
        y.run(queue.offer_all([1, 2, 3])).await;
        y.run(queue.end()).await;
        let taken = y.run(queue.take_all()).await;
        let after_end = y.run(queue.take().either()).await;
        Ok((taken, matches!(after_end, Err(QueueError::Done))))
    });
    assert_eq!(program.run().await.ok(), Some((vec![1, 2, 3], true)));
}

#[test]
fn a_failed_queue_fails_its_takers_with_the_typed_error() {
    let queue = Queue::<u32, String>::make::<Infallible, _>(1, QueueStrategy::Dropping).run_sync();
    let queue = queue.unwrap_or_else(|error| panic!("{error}"));
    assert!(queue.fail_cause_unsafe(Cause::fail(String::from("broken"))));
    assert!(matches!(
        queue.take().run_sync(),
        Err(RunError::Fail(QueueError::Error(error))) if error == "broken"
    ));
}

#[tokio::test]
async fn a_deferred_and_a_latch_coordinate_fibers() {
    let program: Effect<u32> = Effect::generator(|y| async move {
        let (deferred, latch) = (Deferred::<u32>::make_unsafe(), Latch::make_unsafe(false));
        let waiter = y.run(latch.when_open(deferred.await_()).fork_child()).await;
        y.run(deferred.succeed(42)).await;
        y.run(latch.open()).await;
        Ok(y.run(waiter.join()).await)
    });
    assert_eq!(program.run().await.ok(), Some(42));
}

#[tokio::test]
async fn refs_semaphores_and_pubsubs_compose() {
    let (counter, semaphore) = (Ref::make_unsafe(0_u32), Semaphore::make_unsafe(1));
    let program: Effect<Vec<u32>> = Effect::scoped(ScopedEffect::generator(move |y| {
        let (counter, semaphore) = (counter.clone(), semaphore.clone());
        async move {
            let pubsub = y.run(PubSub::bounded(4)).await;
            let subscription = y.scoped(pubsub.subscribe()).await;
            for _ in 0..3 {
                let next =
                    y.run(semaphore.with_permits(1, counter.update_and_get(|n| n + 1))).await;
                y.run(pubsub.publish(next)).await;
            }
            Ok(y.run(subscription.take_all()).await)
        }
    }));
    assert_eq!(program.run().await.ok(), Some(vec![1, 2, 3]));
}
