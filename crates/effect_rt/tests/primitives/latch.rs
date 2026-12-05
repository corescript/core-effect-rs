use effect_rt::{Exit, Latch};

use crate::support::{finished, now, suspended, suspends, value};

#[tokio::test]
async fn release_lets_current_waiters_through_and_open_lets_everyone_through() {
    let latch = Latch::new(false);
    assert!(!latch.is_open());
    let released = suspended(latch.wait()).await;

    assert!(now::<bool>(latch.release()));
    assert!(finished(&released).await.is_success());
    assert!(suspends(latch.wait()));

    let opened =
        suspended(latch.when_open(effect_rt::Effect::from_fn(|| Exit::Success(value("through")))))
            .await;
    assert!(now::<bool>(latch.open()));
    assert!(matches!(finished(&opened).await, Exit::Success(v)
        if v.downcast_ref::<&str>() == Some(&"through")));
    assert!(latch.is_open() && !latch.open_sync() && !latch.release_sync());
}

#[test]
fn closing_reports_whether_the_latch_was_open() {
    let latch = Latch::new(true);
    now::<()>(latch.wait());
    assert!(now::<bool>(latch.close()));
    assert!(!latch.close_sync());
    assert!(suspends(latch.wait()));
}

#[tokio::test]
async fn an_interrupted_waiter_does_not_block_a_later_release() {
    let latch = Latch::new(false);
    let interrupted = suspended(latch.wait()).await;
    let waiting = suspended(latch.wait()).await;

    interrupted.interrupt_fork(None);
    assert!(finished(&interrupted).await.is_failure());
    assert!(latch.release_sync());
    assert!(finished(&waiting).await.is_success());
}
