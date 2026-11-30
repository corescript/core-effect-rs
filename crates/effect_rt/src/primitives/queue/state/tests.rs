use std::sync::Arc;

use super::{Enqueued, Offered, State};
use crate::cause::RawCause;
use crate::primitives::queue::QueueStrategy;
use crate::value::RawValue;

fn item(n: u8) -> RawValue {
    RawValue::owned(n)
}

fn numbers(items: impl IntoIterator<Item = RawValue>) -> Vec<u8> {
    items.into_iter().filter_map(|item| item.take::<u8>().ok()).collect()
}

fn waiting(state: &mut State, items: &[u8]) -> u64 {
    match state.offer_or_enqueue(items.iter().copied().map(item).collect()) {
        Enqueued::Waiting(ticket) => ticket,
        Enqueued::Settled(rejected) => panic!("expected to wait, rejected {:?}", numbers(rejected)),
    }
}

fn take(state: &mut State) -> Option<u8> {
    match state.take() {
        Some(Ok(item)) => item.take::<u8>().ok(),
        _ => None,
    }
}

fn ended() -> super::CauseFn {
    Arc::new(RawCause::empty)
}

#[test]
fn suspended_offers_are_admitted_in_order_as_room_frees_up() {
    let mut state = State::new(Some(1), QueueStrategy::Suspend);
    assert!(matches!(state.offer(item(1)), Offered::Accepted));
    let first = waiting(&mut state, &[2, 3]);
    let second = waiting(&mut state, &[4]);

    assert_eq!(take(&mut state), Some(1));
    assert!(state.settled(first).is_none());
    assert_eq!((take(&mut state), take(&mut state)), (Some(2), Some(3)));
    assert_eq!(state.settled(first).map(numbers), Some(Vec::new()));
    assert_eq!(take(&mut state), Some(4));
    assert_eq!(state.settled(second).map(numbers), Some(Vec::new()));
}

#[test]
fn withdrawing_an_offer_removes_only_its_pending_items() {
    let mut state = State::new(Some(1), QueueStrategy::Suspend);
    assert!(matches!(state.offer(item(1)), Offered::Accepted));
    let withdrawn = waiting(&mut state, &[2]);
    let kept = waiting(&mut state, &[3]);

    state.withdraw(withdrawn);
    assert_eq!(numbers(state.take_fallout().discarded), vec![2]);
    assert_eq!((take(&mut state), take(&mut state)), (Some(1), Some(3)));
    assert!(state.settled(kept).is_some());
}

#[test]
fn a_terminating_queue_is_done_once_drained_including_suspended_offers() {
    let mut state = State::new(Some(1), QueueStrategy::Suspend);
    assert!(matches!(state.offer(item(1)), Offered::Accepted));
    let ticket = waiting(&mut state, &[2]);
    assert!(state.fail(ended()));
    assert!(!state.fail(ended()));
    assert!(matches!(state.offer(item(9)), Offered::Rejected(_)));

    assert_eq!(take(&mut state), Some(1));
    assert!(!state.is_done());
    assert_eq!(take(&mut state), Some(2));
    assert!(state.is_done() && state.settled(ticket).is_some());
    assert!(matches!(state.take(), Some(Err(_))));
}

#[test]
fn shutdown_rejects_suspended_offers_and_discards_items() {
    let mut state = State::new(Some(1), QueueStrategy::Suspend);
    assert!(matches!(state.offer(item(1)), Offered::Accepted));
    let ticket = waiting(&mut state, &[2]);

    assert!(state.shutdown());
    assert!(!state.shutdown());
    assert_eq!(numbers(state.take_fallout().discarded), vec![1]);
    assert_eq!(state.settled(ticket).map(numbers), Some(vec![2]));
    assert!(state.is_done() && state.size() == 0);
}

#[test]
fn a_queue_without_room_hands_suspended_items_straight_to_takers() {
    let mut state = State::new(Some(0), QueueStrategy::Suspend);
    assert!(matches!(state.offer(item(1)), Offered::Full(_)));
    let ticket = waiting(&mut state, &[1]);

    assert!(matches!(state.peek(), Some(Ok(_))));
    assert_eq!(take(&mut state), Some(1));
    assert!(state.settled(ticket).is_some());
    assert!(state.take().is_none());
}

#[test]
fn sliding_discards_the_oldest_item_after_the_lock() {
    let mut state = State::new(Some(1), QueueStrategy::Sliding);
    assert!(matches!(state.offer(item(1)), Offered::Accepted));
    assert!(matches!(state.offer(item(2)), Offered::Accepted));
    assert_eq!(numbers(state.take_fallout().discarded), vec![1]);
    assert_eq!(take(&mut state), Some(2));
}
