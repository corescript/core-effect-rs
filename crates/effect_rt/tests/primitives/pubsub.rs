use std::any::Any;
use std::sync::Arc;

use effect_rt::{QueueStrategy, RawCause, RawPubSub, RawSubscription};

use crate::support::{failure_now, finished, now, suspended, suspends};

type Message = Arc<dyn Any + Send + Sync>;

fn subscribe(pubsub: &RawPubSub) -> RawSubscription {
    now(pubsub.subscribe())
}

#[test]
fn subscribers_share_each_published_message() {
    let pubsub = RawPubSub::new(Some(2), QueueStrategy::Suspend);
    assert_eq!(pubsub.capacity(), Some(2));
    let (first, second) = (subscribe(&pubsub), subscribe(&pubsub));
    let message: Message = Arc::new(String::from("hello"));
    assert!(now::<bool>(pubsub.publish(Arc::clone(&message))));

    let (a, b) = (now::<Message>(first.take()), now::<Message>(second.take()));
    assert!(Arc::ptr_eq(&a, &message) && Arc::ptr_eq(&b, &message));
    assert_eq!(pubsub.size_unsafe(), 0);
}

#[test]
fn batches_and_remaining_count_unread_messages() {
    let pubsub = RawPubSub::new(None, QueueStrategy::Suspend);
    let subscription = subscribe(&pubsub);
    let messages: Vec<Message> = (0..4_u8).map(|n| Arc::new(n) as Message).collect();
    assert!(now::<bool>(pubsub.publish_all(messages)));

    assert_eq!(subscription.remaining_unsafe(), Some(4));
    assert_eq!(now::<usize>(subscription.remaining()), 4);
    assert_eq!(now::<Vec<Message>>(subscription.take_up_to(3)).len(), 3);
    assert!(suspends(subscription.take_between(2, 2)));
    assert_eq!(now::<Vec<Message>>(subscription.take_between(1, 2)).len(), 1);
}

#[test]
fn an_ended_subscription_interrupts_its_takers() {
    let pubsub = RawPubSub::new(Some(1), QueueStrategy::Suspend);
    let subscription = subscribe(&pubsub);
    now::<()>(subscription.unsubscribe());
    subscription.unsubscribe_unsafe();

    assert_eq!(subscription.remaining_unsafe(), None);
    assert!(failure_now(subscription.take()).has_interrupts_only());
    assert!(failure_now(subscription.remaining()).has_interrupts_only());
    assert!(pubsub.publish_unsafe(Arc::new(1_u8)));
}

#[tokio::test]
async fn shutdown_interrupts_waiting_publishers_and_wakes_awaiters() {
    let pubsub = RawPubSub::new(Some(1), QueueStrategy::Suspend);
    let subscription = subscribe(&pubsub);
    assert!(pubsub.publish_unsafe(Arc::new(1_u8)));
    assert!(!pubsub.publish_unsafe(Arc::new(2_u8)));
    let publisher = suspended(pubsub.publish(Arc::new(2_u8))).await;
    let awaiting = suspended(pubsub.await_shutdown()).await;

    now::<()>(pubsub.shutdown());
    assert!(finished(&publisher).await.cause().is_some_and(RawCause::has_interrupts_only));
    assert!(finished(&awaiting).await.is_success());
    assert!(pubsub.is_shutdown_unsafe() && pubsub.size_unsafe() == 0);
    assert!(failure_now(subscription.take()).has_interrupts_only());
    assert!(!pubsub.publish_unsafe(Arc::new(3_u8)));
}

#[tokio::test]
async fn a_sliding_pubsub_never_makes_publishers_wait() {
    let pubsub = RawPubSub::new(Some(1), QueueStrategy::Sliding);
    let subscription = subscribe(&pubsub);
    assert!(pubsub.publish_unsafe(Arc::new(1_u8)) && pubsub.publish_unsafe(Arc::new(2_u8)));

    let latest = now::<Message>(subscription.take());
    assert_eq!(latest.downcast_ref::<u8>(), Some(&2));
    let waiter = suspended(subscription.take()).await;
    waiter.interrupt_fork(None);
    assert!(finished(&waiter).await.is_failure());
}
