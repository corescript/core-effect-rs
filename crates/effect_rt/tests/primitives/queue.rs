use effect_rt::{QueueStrategy, RawCause, RawExit, RawFailure, RawQueue, RawValue};

use crate::support::{failure_now, finished, now, suspended, suspends, value};

fn items(numbers: &[u8]) -> Vec<RawValue> {
    numbers.iter().map(|n| value(*n)).collect()
}

fn numbers(values: Vec<RawValue>) -> Vec<u8> {
    values.into_iter().filter_map(|v| v.take::<u8>().ok()).collect()
}

#[test]
fn reports_its_shape_and_size() {
    let queue = RawQueue::new(Some(3), QueueStrategy::Dropping);
    assert_eq!(queue.capacity(), Some(3));
    assert_eq!(queue.strategy(), QueueStrategy::Dropping);
    assert!(queue.offer_unsafe(value(1_u8)));
    assert_eq!(queue.size_unsafe(), 1);
    assert_eq!(RawQueue::new(None, QueueStrategy::Suspend).capacity(), None);
}

#[test]
fn each_taker_gets_its_own_termination_cause() {
    let queue = RawQueue::new(Some(2), QueueStrategy::Suspend);
    assert!(now::<bool>(
        queue.fail_cause(|| RawCause::fail(RawFailure::new(String::from("gone"))))
    ));
    assert!(!queue.fail_cause_unsafe(RawCause::empty));

    for _ in 0..2 {
        let (mut reasons, _) = failure_now(queue.take()).into_parts();
        let Some(effect_rt::RawReason::Fail(failure)) = reasons.pop() else {
            panic!("expected a single typed failure, got {reasons:?}");
        };
        assert!(reasons.is_empty());
        assert_eq!(failure.take::<String>().ok().as_deref(), Some("gone"));
    }
    now::<()>(queue.await_done());
}

#[test]
fn offer_all_reports_what_the_queue_did_not_accept() {
    let dropping = RawQueue::new(Some(2), QueueStrategy::Dropping);
    assert_eq!(numbers(now(dropping.offer_all(items(&[1, 2, 3])))), vec![3]);

    let sliding = RawQueue::new(Some(2), QueueStrategy::Sliding);
    assert!(now::<Vec<RawValue>>(sliding.offer_all(items(&[1, 2, 3]))).is_empty());
    assert_eq!(numbers(now(sliding.take_between(1, 5))), vec![2, 3]);

    let closed = RawQueue::new(None, QueueStrategy::Suspend);
    assert!(closed.shutdown_unsafe());
    assert_eq!(numbers(now(closed.offer_all(items(&[4])))), vec![4]);
}

#[test]
fn peek_inspects_without_taking() {
    let queue = RawQueue::new(Some(2), QueueStrategy::Suspend);
    assert!(suspends(queue.peek(|item| RawExit::Success(value(item.is::<u8>())))));
    assert!(queue.offer_unsafe(value(5_u8)));

    assert!(now::<bool>(queue.peek(|item| RawExit::Success(value(item.is::<u8>())))));
    assert_eq!(queue.poll_unsafe().and_then(|v| v.take::<u8>().ok()), Some(5));
    assert!(now::<Option<RawValue>>(queue.poll()).is_none());
}

#[tokio::test]
async fn shutdown_rejects_a_waiting_offer_and_ends_waiting_takers() {
    let full = RawQueue::new(Some(1), QueueStrategy::Suspend);
    assert!(full.offer_unsafe(value(1_u8)));
    let offer = suspended(full.offer(value(2_u8))).await;
    let empty = RawQueue::new(Some(1), QueueStrategy::Suspend);
    let taker = suspended(empty.take()).await;
    let awaiting = suspended(empty.await_done()).await;

    assert!(now::<bool>(full.shutdown()) && empty.shutdown_unsafe());
    assert!(
        matches!(finished(&offer).await, RawExit::Success(v) if v.downcast_ref() == Some(&false))
    );
    assert!(finished(&taker).await.cause().is_some_and(RawCause::has_interrupts_only));
    assert!(finished(&awaiting).await.is_success());
    assert_eq!(full.size_unsafe(), 0);
    assert!(numbers(now(full.clear())).is_empty());
}

#[tokio::test]
async fn an_interrupted_offer_withdraws_its_item_and_an_interrupted_taker_takes_none() {
    let queue = RawQueue::new(Some(1), QueueStrategy::Suspend);
    assert!(queue.offer_unsafe(value(1_u8)));
    let offer = suspended(queue.offer(value(2_u8))).await;
    offer.interrupt_fork(None);
    assert!(finished(&offer).await.is_failure());
    assert_eq!(numbers(now(queue.clear())), vec![1]);

    let taker = suspended(queue.take()).await;
    taker.interrupt_fork(None);
    assert!(finished(&taker).await.is_failure());
    assert!(queue.offer_unsafe(value(3_u8)));
    assert_eq!(now::<u8>(queue.take()), 3);
}
