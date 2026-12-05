use std::convert::Infallible;

use effect_std::{Cause, Defect, Dequeue, Enqueue, Queue, QueueError, QueueStrategy, RunError};

use crate::support::{Plain, interrupted, joined, now, suspended, suspends};

fn queue<E: Clone + Send + Sync + 'static>(capacity: usize) -> Queue<u32, E> {
    now(Queue::bounded::<(), _>(capacity))
}

fn take_now<E>(queue: &Queue<u32, E>) -> u32
where
    E: Clone + Send + Sync + std::fmt::Debug + 'static,
{
    now(queue.take())
}

fn take_error<E>(queue: &Queue<u32, E>) -> RunError<QueueError<E>>
where
    E: Clone + Send + Sync + 'static,
{
    match queue.take().run_sync() {
        Ok(item) => panic!("expected a failure, took {item}"),
        Err(error) => error,
    }
}

#[test]
fn items_come_out_in_the_order_they_went_in() {
    let queue = queue::<Infallible>(4);
    assert!(now(queue.offer::<(), _>(1)));
    assert!(queue.offer_sync(2));
    assert!(now(queue.offer_all::<(), _>([3, 4])).is_empty());

    assert_eq!(take_now(&queue), 1);
    assert_eq!(now(queue.take_all()), vec![2, 3, 4]);
}

#[tokio::test]
async fn take_waits_on_an_empty_queue_until_an_offer_arrives() {
    let queue = queue::<Infallible>(2);
    assert!(suspends(queue.take()));
    let taker = suspended(queue.take()).await;

    assert!(queue.offer_sync(9));
    assert_eq!(joined(taker).await.ok(), Some(9));
    assert_eq!(now(queue.len::<(), _>()), 0);
}

#[tokio::test]
async fn a_full_bounded_queue_makes_offers_wait_for_room() {
    let queue = queue::<Infallible>(1);
    assert!(queue.offer_sync(1));
    assert!(!queue.offer_sync(2));
    assert!(suspends(queue.offer::<(), _>(2)));
    let offer = suspended(queue.offer::<(), _>(2)).await;

    assert_eq!(take_now(&queue), 1);
    assert_eq!(joined(offer).await.ok(), Some(true));
    assert_eq!(take_now(&queue), 2);
}

#[test]
fn a_dropping_queue_rejects_offers_while_full() {
    let queue: Queue<u32> = now(Queue::dropping::<(), _>(2));
    assert!(now(queue.offer::<(), _>(1)) && queue.offer_sync(2));
    assert!(!now(queue.offer::<(), _>(3)));
    assert_eq!(now(queue.offer_all::<(), _>([4, 5])), vec![4, 5]);
    assert_eq!(now(queue.take_all()), vec![1, 2]);
}

#[test]
fn a_sliding_queue_drops_its_oldest_items_to_make_room() {
    let queue: Queue<u32> = now(Queue::sliding::<(), _>(2));
    for item in 1..=3 {
        assert!(queue.offer_sync(item));
    }
    assert_eq!(now(queue.take_all()), vec![2, 3]);
    assert!(now(queue.offer_all::<(), _>([4, 5, 6])).is_empty());
    assert_eq!(now(queue.take_all()), vec![5, 6]);
}

#[test]
fn make_applies_the_given_strategy() {
    let queue: Queue<u32> = now(Queue::make::<(), _>(1, QueueStrategy::Dropping));
    assert!(queue.offer_sync(1));
    assert!(!now(queue.offer::<(), _>(2)));
}

#[test]
fn an_unbounded_queue_accepts_every_offer() {
    let queue: Queue<u32> = now(Queue::unbounded::<(), _>());
    assert_eq!(queue.capacity(), None);
    assert!(now(queue.offer_all::<(), _>(0..100)).is_empty());
    assert_eq!(now(queue.len::<(), _>()), 100);
    assert!(!now(queue.is_full::<(), _>()));
}

#[test]
fn queries_report_capacity_and_fill() {
    let queue = queue::<Infallible>(2);
    assert_eq!(queue.capacity(), Some(2));
    assert!(now(queue.is_empty::<(), _>()));
    assert!(queue.offer_sync(1) && queue.offer_sync(2));
    assert_eq!(now(queue.len::<(), _>()), 2);
    assert!(now(queue.is_full::<(), _>()));
    assert!(!now(queue.is_empty::<(), _>()));
}

#[test]
fn ending_lets_takers_drain_the_queue_then_fail_with_done() {
    let queue = queue::<Infallible>(4);
    assert!(queue.offer_sync(1) && queue.offer_sync(2));
    assert!(now(queue.end::<(), _>()));
    assert!(!queue.end_sync());
    assert!(!now(queue.offer::<(), _>(3)));

    assert_eq!(take_now(&queue), 1);
    assert_eq!(take_now(&queue), 2);
    assert!(matches!(take_error(&queue), RunError::Fail(QueueError::Done)));
    assert!(matches!(now_take_all_error(&queue), RunError::Fail(QueueError::Done)));
    now(queue.await_shutdown::<(), _>());
}

fn now_take_all_error<E: Clone + Send + Sync + 'static>(
    queue: &Queue<u32, E>,
) -> RunError<QueueError<E>> {
    match queue.take_all().run_sync() {
        Ok(items) => panic!("expected a failure, took {items:?}"),
        Err(error) => error,
    }
}

#[test]
fn failing_fails_every_taker_after_the_drain() {
    let queue = queue::<String>(4);
    assert!(queue.offer_sync(1));
    assert!(now(queue.fail::<(), _>(String::from("boom"))));
    assert!(!now(queue.fail::<(), _>(String::from("again"))));

    assert!(suspends(queue.await_shutdown::<(), _>()));
    assert_eq!(take_now(&queue), 1);
    for _ in 0..2 {
        assert!(matches!(take_error(&queue), RunError::Fail(QueueError::Error(e)) if e == "boom"));
    }
    now(queue.await_shutdown::<(), _>());
}

#[test]
fn a_failure_cause_with_a_defect_kills_takers() {
    let dying = queue::<String>(1);
    assert!(dying.fail_cause_sync(Cause::die(Defect::new("bug"))));
    assert!(matches!(take_error(&dying), RunError::Defect(_)));

    let typed = queue::<String>(1);
    assert!(now(typed.fail_cause::<(), _>(Cause::fail(String::from("typed")))));
    assert!(matches!(take_error(&typed), RunError::Fail(QueueError::Error(e)) if e == "typed"));
}

#[tokio::test]
async fn waiting_takers_fail_when_the_queue_ends() {
    let queue = queue::<Infallible>(1);
    let taker = suspended(queue.take()).await;

    assert!(queue.end_sync());
    assert!(matches!(joined(taker).await, Err(RunError::Fail(QueueError::Done))));
}

#[tokio::test]
async fn offers_waiting_when_the_queue_ends_are_still_delivered() {
    let queue = queue::<Infallible>(1);
    assert!(queue.offer_sync(1));
    let offer = suspended(queue.offer::<(), _>(2)).await;

    assert!(queue.end_sync());
    assert_eq!(take_now(&queue), 1);
    assert_eq!(joined(offer).await.ok(), Some(true));
    assert_eq!(take_now(&queue), 2);
    assert!(matches!(take_error(&queue), RunError::Fail(QueueError::Done)));
}

#[tokio::test]
async fn shutdown_discards_items_rejects_offers_and_interrupts_takers() {
    let queue = queue::<Infallible>(1);
    assert!(queue.offer_sync(1));
    let offer = suspended(queue.offer::<(), _>(2)).await;

    assert!(now(queue.shutdown::<(), _>()));
    assert!(!now(queue.shutdown::<(), _>()));
    assert_eq!(joined(offer).await.ok(), Some(false));
    assert_eq!(now(queue.len::<(), _>()), 0);
    assert!(matches!(take_error(&queue), RunError::Interrupted));
    assert!(!queue.offer_sync(3));
    now(queue.await_shutdown::<(), _>());
}

#[tokio::test]
async fn shutdown_interrupts_waiting_takers() {
    let queue = queue::<Infallible>(1);
    let taker = suspended(queue.take()).await;

    assert!(now(queue.shutdown::<(), _>()));
    assert!(matches!(joined(taker).await, Err(RunError::Interrupted)));
}

#[test]
fn take_between_waits_for_the_minimum_and_takes_up_to_the_maximum() {
    let queue = queue::<Infallible>(10);
    assert!(queue.offer_sync(1));
    assert!(suspends(queue.take_between(2, 3)));

    assert!(now(queue.offer_all::<(), _>([2, 3, 4])).is_empty());
    assert_eq!(now(queue.take_between(2, 3)), vec![1, 2, 3]);
    assert_eq!(now(queue.take_between(0, 5)), vec![4]);
    assert_eq!(now(queue.take_between(0, 5)), Vec::<u32>::new());
}

#[test]
fn take_between_never_waits_for_more_than_the_capacity() {
    let queue = queue::<Infallible>(2);
    assert!(queue.offer_sync(1) && queue.offer_sync(2));
    assert_eq!(now(queue.take_between(5, 5)), vec![1, 2]);
}

#[test]
fn take_between_yields_what_is_left_once_the_queue_ends() {
    let queue = queue::<Infallible>(4);
    assert!(queue.offer_sync(1));
    assert!(queue.end_sync());
    assert_eq!(now(queue.take_between(3, 5)), vec![1]);
    assert!(matches!(take_error(&queue), RunError::Fail(QueueError::Done)));
}

#[test]
fn poll_peek_and_clear_never_wait() {
    let queue = queue::<Infallible>(4);
    assert_eq!(now(queue.poll::<(), _>()), None);
    assert!(suspends(queue.peek()));
    assert!(now(queue.offer_all::<(), _>([1, 2, 3])).is_empty());

    assert_eq!(now(queue.peek()), 1);
    assert_eq!(now(queue.poll::<(), _>()), Some(1));
    assert_eq!(now(queue.clear::<(), _>()), vec![2, 3]);
    assert_eq!(now(queue.clear::<(), _>()), Vec::<u32>::new());
}

#[tokio::test]
async fn clearing_makes_room_for_waiting_offers() {
    let queue = queue::<Infallible>(1);
    assert!(queue.offer_sync(1));
    let offer = suspended(queue.offer::<(), _>(2)).await;

    assert_eq!(now(queue.clear::<(), _>()), vec![1]);
    assert_eq!(joined(offer).await.ok(), Some(true));
    assert_eq!(take_now(&queue), 2);
}

#[tokio::test]
async fn an_interrupted_taker_takes_nothing() {
    let queue = queue::<Infallible>(1);
    let taker = suspended(queue.take()).await;

    assert!(matches!(interrupted(taker).await, Err(RunError::Interrupted)));
    assert!(queue.offer_sync(5));
    assert_eq!(take_now(&queue), 5);
}

#[tokio::test]
async fn an_interrupted_offer_withdraws_its_item() {
    let queue = queue::<Infallible>(1);
    assert!(queue.offer_sync(1));
    let offer = suspended(queue.offer::<(), _>(2)).await;

    assert!(matches!(interrupted(offer).await, Err(RunError::Interrupted)));
    assert_eq!(take_now(&queue), 1);
    assert_eq!(now(queue.poll::<(), _>()), None);
    assert!(queue.offer_sync(3));
}

#[test]
fn an_offer_runs_once() {
    let queue = queue::<Infallible>(4);
    let offer: Plain<bool> = queue.offer(1);

    assert!(now(offer.clone()));
    assert!(matches!(offer.run_sync(), Err(RunError::Defect(_))));
    assert_eq!(now(queue.len::<(), _>()), 1);
}

#[tokio::test]
async fn a_zero_capacity_queue_hands_items_from_offers_to_takers() {
    let queue = queue::<Infallible>(0);
    assert!(!queue.offer_sync(1));
    let offer = suspended(queue.offer::<(), _>(1)).await;

    assert_eq!(take_now(&queue), 1);
    assert_eq!(joined(offer).await.ok(), Some(true));
}

#[tokio::test]
async fn offer_all_waits_until_the_queue_has_taken_every_item() {
    let queue = queue::<Infallible>(2);
    let offer = suspended(queue.offer_all::<(), _>([1, 2, 3, 4])).await;

    assert_eq!(now(queue.take_all()), vec![1, 2]);
    assert_eq!(joined(offer).await.ok(), Some(Vec::new()));
    assert_eq!(now(queue.take_all()), vec![3, 4]);
}

#[test]
fn items_need_not_be_clone() {
    struct Ticket(u8);
    let queue: Queue<Ticket> = now(Queue::bounded::<(), _>(1));

    assert!(queue.offer_sync(Ticket(4)));
    assert_eq!(now(queue.take()).0, 4);
}

#[test]
fn new_creates_a_queue_outside_any_effect() {
    let queue: Queue<u32> = Queue::new(1, QueueStrategy::Dropping);
    assert_eq!(queue.capacity(), Some(1));
    assert!(queue.offer_sync(1));
    assert!(!queue.offer_sync(2));
    assert_eq!(now(queue.len::<(), _>()), 1);
    assert_eq!(take_now(&queue), 1);
}

#[test]
fn fail_sync_fails_takers_once_the_items_are_taken() {
    let queue = queue::<String>(2);
    assert!(queue.offer_sync(1));
    assert!(queue.fail_sync(String::from("broken")));
    assert!(!queue.fail_sync(String::from("again")));
    assert!(!queue.offer_sync(2));

    assert_eq!(take_now(&queue), 1);
    assert!(matches!(take_error(&queue), RunError::Fail(QueueError::Error(e)) if e == "broken"));
}

#[test]
fn queue_errors_describe_themselves() {
    assert_eq!(QueueError::<String>::Done.to_string(), "the queue is done");
    assert_eq!(QueueError::Error("boom").to_string(), "the queue failed: boom");
}
