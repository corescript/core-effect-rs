use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{Concurrency, Effect, FiberMap, NoRequirements, ScopedEffect};

const WORKERS: usize = 8;
const RUNS_PER_WORKER: usize = 100;

type Jobs = FiberMap<usize, (), Infallible>;

/// A job that holds a resource across a yield, counting acquisitions and releases.
fn job(acquired: &Arc<AtomicUsize>, released: &Arc<AtomicUsize>) -> Effect<(), Infallible> {
    let (acquired, released) = (Arc::clone(acquired), Arc::clone(released));
    Effect::acquire_use_release(
        Effect::sync(move || acquired.fetch_add(1, Ordering::SeqCst)).as_void(),
        |()| Effect::yield_now(),
        move |(), _| {
            let released = Arc::clone(&released);
            Effect::sync(move || released.fetch_add(1, Ordering::SeqCst))
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_contended_fiber_map_releases_every_fiber_it_started() {
    let (acquired, released) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let job = job(&acquired, &released);
    let program: Effect<usize, Infallible, NoRequirements> =
        Effect::scoped(Jobs::make().flat_map(move |jobs: Jobs| {
            let job = job.clone();
            let workers = (0..WORKERS).map(move |worker| {
                let (jobs, job) = (jobs.clone(), job.clone());
                let runs = (0..RUNS_PER_WORKER)
                    .map(move |run| jobs.run((worker + run) % 4, job.clone(), false).as_void());
                Effect::all(runs, Concurrency::Sequential).as_void()
            });
            let contended = Effect::all(workers, Concurrency::Unbounded);
            ScopedEffect::from(contended.as_value(WORKERS * RUNS_PER_WORKER))
        }));

    assert_eq!(program.run().await.ok(), Some(WORKERS * RUNS_PER_WORKER));
    assert!(acquired.load(Ordering::SeqCst) > 0, "jobs ran");
    assert_eq!(acquired.load(Ordering::SeqCst), released.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_only_if_missing_runs_start_one_fiber_per_key() {
    const CALLERS: usize = 64;
    let started = Arc::new(AtomicUsize::new(0));
    let job: Effect<(), Infallible> = {
        let started = Arc::clone(&started);
        Effect::sync(move || started.fetch_add(1, Ordering::SeqCst)).zip_right(Effect::never())
    };
    for _ in 0..20 {
        started.store(0, Ordering::SeqCst);
        let job = job.clone();
        let program: Effect<usize, Infallible, NoRequirements> =
            Effect::scoped(Jobs::make().flat_map(move |jobs: Jobs| {
                let callers = (0..CALLERS).map(|_| jobs.run(0, job.clone(), true).as_void());
                ScopedEffect::from(
                    Effect::all(callers, Concurrency::Unbounded).zip_right(jobs.size()),
                )
            }));
        assert_eq!(program.run().await.ok(), Some(1));
        assert_eq!(started.load(Ordering::SeqCst), 1);
    }
}
