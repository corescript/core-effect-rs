use effect_std::{PubSub, RunError, Subscription};

use crate::support::{Plain, interrupted, joined, now, suspended, suspends};

fn bounded(capacity: usize) -> PubSub<u32> {
    now(PubSub::bounded::<(), _>(capacity))
}

fn subscribe(pubsub: &PubSub<u32>) -> Subscription<u32> {
    now(pubsub.subscribe::<(), _>())
}

fn take_all(subscription: &Subscription<u32>) -> Vec<u32> {
    now(subscription.take_all::<(), _>())
}

#[test]
fn each_subscriber_receives_every_message_published_after_it_subscribed() {
    let pubsub = bounded(4);
    let early = subscribe(&pubsub);
    assert!(now(pubsub.publish::<(), _>(1)));
    let late = subscribe(&pubsub);
    assert!(now(pubsub.publish_all::<(), _>([2, 3])));

    assert_eq!(take_all(&early), vec![1, 2, 3]);
    assert_eq!(take_all(&late), vec![2, 3]);
}

#[test]
fn messages_published_without_subscribers_are_discarded() {
    let pubsub = bounded(1);
    assert!(pubsub.publish_unsafe(1) && pubsub.publish_unsafe(2));
    assert_eq!(now(pubsub.size::<(), _>()), 0);

    let subscription = subscribe(&pubsub);
    assert_eq!(now(subscription.remaining::<(), _>()), 0);
}

#[tokio::test]
async fn a_bounded_pubsub_waits_for_its_slowest_subscriber() {
    let pubsub = bounded(1);
    let (fast, slow) = (subscribe(&pubsub), subscribe(&pubsub));
    assert!(pubsub.publish_unsafe(1));
    assert!(!pubsub.publish_unsafe(2));
    assert!(suspends(pubsub.publish::<(), _>(2)));
    let publisher = suspended(pubsub.publish::<(), _>(2)).await;

    assert_eq!(now(fast.take::<(), _>()), 1);
    assert!(suspends(pubsub.publish::<(), _>(3)));
    assert_eq!(now(slow.take::<(), _>()), 1);
    assert_eq!(joined(publisher).await.ok(), Some(true));
    assert_eq!((take_all(&fast), take_all(&slow)), (vec![2], vec![2]));
}

#[test]
fn a_dropping_pubsub_rejects_messages_while_full() {
    let pubsub: PubSub<u32> = now(PubSub::dropping::<(), _>(1));
    let subscription = subscribe(&pubsub);
    assert!(now(pubsub.publish::<(), _>(1)));
    assert!(!now(pubsub.publish::<(), _>(2)));
    assert!(!now(pubsub.publish_all::<(), _>([3, 4])));
    assert_eq!(take_all(&subscription), vec![1]);
}

#[test]
fn a_sliding_pubsub_drops_its_oldest_messages() {
    let pubsub: PubSub<u32> = now(PubSub::sliding::<(), _>(2));
    let subscription = subscribe(&pubsub);
    assert!(now(pubsub.publish_all::<(), _>([1, 2, 3])));
    assert_eq!(take_all(&subscription), vec![2, 3]);
}

#[test]
fn an_unbounded_pubsub_never_waits() {
    let pubsub: PubSub<u32> = now(PubSub::unbounded::<(), _>());
    let subscription = subscribe(&pubsub);
    assert_eq!(pubsub.capacity(), None);
    assert!(now(pubsub.publish_all::<(), _>(0..50)));
    assert_eq!(now(subscription.remaining::<(), _>()), 50);
}

#[test]
fn size_counts_messages_some_subscriber_has_not_taken() {
    let pubsub = bounded(4);
    assert_eq!(pubsub.capacity(), Some(4));
    let (first, second) = (subscribe(&pubsub), subscribe(&pubsub));
    assert!(now(pubsub.publish_all::<(), _>([1, 2])));
    assert_eq!(now(pubsub.size::<(), _>()), 2);

    assert_eq!(take_all(&first), vec![1, 2]);
    assert_eq!(now(pubsub.size::<(), _>()), 2);
    assert_eq!(now(second.take::<(), _>()), 1);
    assert_eq!(now(pubsub.size::<(), _>()), 1);
}

#[test]
fn take_up_to_and_take_between_take_batches() {
    let pubsub = bounded(8);
    let subscription = subscribe(&pubsub);
    assert_eq!(now(subscription.take_up_to::<(), _>(3)), Vec::<u32>::new());
    assert!(now(pubsub.publish_all::<(), _>([1, 2, 3, 4, 5])));

    assert_eq!(now(subscription.take_up_to::<(), _>(2)), vec![1, 2]);
    assert!(suspends(subscription.take_between::<(), _>(4, 4)));
    assert_eq!(now(subscription.take_between::<(), _>(2, 2)), vec![3, 4]);
    assert_eq!(now(subscription.take_between::<(), _>(1, 9)), vec![5]);
}

#[tokio::test]
async fn unsubscribing_frees_room_and_interrupts_takers() {
    let pubsub = bounded(1);
    let (reader, leaver) = (subscribe(&pubsub), subscribe(&pubsub));
    assert!(pubsub.publish_unsafe(1));
    assert_eq!(now(reader.take::<(), _>()), 1);
    assert!(!pubsub.publish_unsafe(2));
    now(leaver.unsubscribe::<(), _>());
    assert!(pubsub.publish_unsafe(2));

    let idle = subscribe(&pubsub);
    let waiting = suspended(idle.take::<(), _>()).await;
    now(idle.unsubscribe::<(), _>());
    assert!(matches!(joined(waiting).await, Err(RunError::Interrupted)));
    assert!(matches!(idle.take::<(), _>().run_sync(), Err(RunError::Interrupted)));
    assert!(matches!(idle.remaining::<(), _>().run_sync(), Err(RunError::Interrupted)));
}

#[test]
fn dropping_the_last_clone_of_a_subscription_unsubscribes() {
    let pubsub = bounded(1);
    let subscription = subscribe(&pubsub);
    let clone = subscription.clone();
    assert!(pubsub.publish_unsafe(1));

    drop(subscription);
    assert!(!pubsub.publish_unsafe(2));
    drop(clone);
    assert_eq!(now(pubsub.size::<(), _>()), 0);
    assert!(pubsub.publish_unsafe(2));
}

#[tokio::test]
async fn shutdown_ends_subscriptions_and_interrupts_waiting_publishers() {
    let pubsub = bounded(1);
    let subscription = subscribe(&pubsub);
    assert!(pubsub.publish_unsafe(1));
    let publisher = suspended(pubsub.publish::<(), _>(2)).await;
    let waiting = suspended(pubsub.await_shutdown::<(), _>()).await;

    now(pubsub.shutdown::<(), _>());
    assert!(matches!(joined(publisher).await, Err(RunError::Interrupted)));
    assert!(joined(waiting).await.is_ok());
    assert!(matches!(subscription.take::<(), _>().run_sync(), Err(RunError::Interrupted)));
    assert!(!now(pubsub.publish::<(), _>(3)));
    assert_eq!(now(pubsub.size::<(), _>()), 0);
}

#[tokio::test]
async fn an_interrupted_subscriber_loses_no_message() {
    let pubsub = bounded(2);
    let subscription = subscribe(&pubsub);
    let taker = suspended(subscription.take::<(), _>()).await;

    assert!(matches!(interrupted(taker).await, Err(RunError::Interrupted)));
    assert!(pubsub.publish_unsafe(7));
    assert_eq!(now(subscription.take::<(), _>()), 7);
}

#[tokio::test]
async fn an_interrupted_publisher_publishes_nothing() {
    let pubsub = bounded(1);
    let subscription = subscribe(&pubsub);
    assert!(pubsub.publish_unsafe(1));
    let publisher: Plain<bool> = pubsub.publish(2);
    let publisher = suspended(publisher).await;

    assert!(matches!(interrupted(publisher).await, Err(RunError::Interrupted)));
    assert_eq!(take_all(&subscription), vec![1]);
    assert_eq!(now(subscription.take_up_to::<(), _>(1)), Vec::<u32>::new());
}
