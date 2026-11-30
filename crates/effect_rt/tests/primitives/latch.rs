use effect_rt::{RawExit, RawLatch};

use crate::support::{finished, now, suspended, suspends, value};

#[tokio::test]
async fn release_lets_current_waiters_through_and_open_lets_everyone_through() {
    let latch = RawLatch::new(false);
    assert!(!latch.is_open());
    let released = suspended(latch.await_()).await;

    assert!(now::<bool>(latch.release()));
    assert!(finished(&released).await.is_success());
    assert!(suspends(latch.await_()));

    let opened = suspended(
        latch.when_open(effect_rt::RawEffect::from_fn(|| RawExit::Success(value("through")))),
    )
    .await;
    assert!(now::<bool>(latch.open()));
    assert!(matches!(finished(&opened).await, RawExit::Success(v)
        if v.downcast_ref::<&str>() == Some(&"through")));
    assert!(latch.is_open() && !latch.open_unsafe() && !latch.release_unsafe());
}

#[test]
fn closing_reports_whether_the_latch_was_open() {
    let latch = RawLatch::new(true);
    now::<()>(latch.await_());
    assert!(now::<bool>(latch.close()));
    assert!(!latch.close_unsafe());
    assert!(suspends(latch.await_()));
}

#[tokio::test]
async fn an_interrupted_waiter_does_not_block_a_later_release() {
    let latch = RawLatch::new(false);
    let interrupted = suspended(latch.await_()).await;
    let waiting = suspended(latch.await_()).await;

    interrupted.interrupt_fork(None);
    assert!(finished(&interrupted).await.is_failure());
    assert!(latch.release_unsafe());
    assert!(finished(&waiting).await.is_success());
}
