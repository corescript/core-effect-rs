use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use effect_std::{Effect, NoRequirements};
use tokio::sync::watch;

const FIBERS: usize = 500;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupting_many_fibers_at_once_releases_each_resource_exactly_once() {
    let (acquired, _) = watch::channel(0_usize);
    let (acquired, released) = (Arc::new(acquired), Arc::new(AtomicUsize::new(0)));
    let resource: Effect<(), Infallible> = {
        let (acquired, released) = (Arc::clone(&acquired), Arc::clone(&released));
        Effect::<(), Infallible>::acquire_use_release(
            Effect::sync(move || acquired.send_modify(|count| *count += 1)),
            |()| Effect::<(), Infallible>::never(),
            move |(), _| {
                let released = Arc::clone(&released);
                Effect::sync(move || released.fetch_add(1, Ordering::SeqCst))
            },
        )
    };
    let fibers: Vec<_> = (0..FIBERS).map(|_| resource.clone().run_fork()).collect();
    let all_acquired = acquired.subscribe().wait_for(|count| *count == FIBERS).await.is_ok();
    assert!(all_acquired);

    let handles: Vec<_> = fibers.iter().map(|fiber| fiber.interrupt_handle()).collect();
    let storms: Vec<_> = (0..4)
        .map(|_| {
            let handles = handles.clone();
            tokio::spawn(async move { handles.iter().for_each(|handle| handle.interrupt_now()) })
        })
        .collect();
    for storm in storms {
        assert!(storm.await.is_ok());
    }
    for fiber in fibers {
        let exit = tokio::time::timeout(
            Duration::from_secs(10),
            fiber.await_exit::<Infallible, NoRequirements>().run(),
        )
        .await;
        assert!(matches!(exit, Ok(Ok(exit)) if exit.has_interruption()));
    }
    assert_eq!(released.load(Ordering::SeqCst), FIBERS);
}
