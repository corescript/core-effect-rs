use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{Effect, Effectful, Layer, ManagedRuntime, Service, Single};

#[derive(Clone)]
struct Pool;

impl Service for Pool {
    const ID: &'static str = "stress/Pool";
}

fn pool_layer(built: &Arc<AtomicUsize>, released: &Arc<AtomicUsize>) -> Layer<Single<Pool>> {
    let (built, released) = (Arc::clone(built), Arc::clone(released));
    Layer::scoped(Effect::acquire_release(
        Effect::sync(move || {
            built.fetch_add(1, Ordering::SeqCst);
            Pool
        }),
        move |_, _| {
            let released = Arc::clone(&released);
            Effect::sync(move || released.fetch_add(1, Ordering::SeqCst))
        },
    ))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_runs_and_disposal_build_at_most_once_and_release_what_they_build() {
    for _ in 0..50 {
        let (built, released) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let runtime = ManagedRuntime::new(pool_layer(&built, &released));
        let runs: Vec<_> = (0..16)
            .map(|_| {
                let runtime = runtime.clone();
                tokio::spawn(async move {
                    drop(runtime.run(Effect::<(), String, _>::service::<Pool>().discard()).await);
                })
            })
            .collect();
        let disposing = {
            let runtime = runtime.clone();
            tokio::spawn(async move { runtime.dispose().await })
        };
        for run in runs {
            assert!(run.await.is_ok());
        }
        assert!(disposing.await.is_ok());
        runtime.dispose().await;

        assert!(built.load(Ordering::SeqCst) <= 1);
        assert_eq!(built.load(Ordering::SeqCst), released.load(Ordering::SeqCst));
    }
}
