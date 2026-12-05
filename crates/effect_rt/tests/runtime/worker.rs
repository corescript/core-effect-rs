use std::cell::RefCell;
use std::io::ErrorKind;
use std::sync::Arc;
use std::thread;

use effect_rt::{Context, Effect, Exit, Fiber, ForkOptions, Latch, Value, Worker};

use crate::support::{Gate, Log, PATIENCE, entries, failure, finished, record, success};

fn thread_name() -> Effect {
    Effect::from_fn(|| Exit::Success(Value::owned(thread::current().name().map(String::from))))
}

/// An effect that waits for `gate` on the worker, giving up after [`PATIENCE`], and records which
/// happened, so a caller that blocks the gate's opener fails the test instead of hanging it.
fn record_release(log: &Log, gate: &Gate) -> Effect {
    let (log, gate) = (Arc::clone(log), gate.clone());
    Effect::from_future(move || {
        let (log, gate) = (Arc::clone(&log), gate.clone());
        async move {
            let released = tokio::time::timeout(PATIENCE, gate.until_open()).await.is_ok();
            let entry = if released { "finalizer released" } else { "finalizer timed out" };
            log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(entry);
            Exit::unit()
        }
    })
}

#[tokio::test]
async fn effects_and_their_children_run_on_the_workers_own_thread() {
    let worker = Worker::new("effect-rt-worker").expect("the worker starts");
    let child =
        thread_name().fork(ForkOptions::new()).flat_map(|fiber| match fiber.take::<Arc<Fiber>>() {
            Ok(fiber) => fiber.join(),
            Err(defect) => Effect::die(defect),
        });
    let both = Effect::all([thread_name(), child], effect_rt::Concurrency::Sequential);

    let names: Vec<Option<String>> =
        success::<Vec<Value>>(worker.run(both, Context::empty()).await)
            .into_iter()
            .map(|name| name.take::<Option<String>>().unwrap_or_default())
            .collect();

    assert_eq!(worker.label(), "effect-rt-worker");
    assert_eq!(names, vec![Some(String::from("effect-rt-worker")); 2]);
    worker.shutdown().await;
}

#[tokio::test]
async fn workers_do_not_share_threads() {
    let (first, second) = (Worker::new("first-worker"), Worker::new("second-worker"));
    let (first, second) = (first.expect("starts"), second.expect("starts"));

    let on_first = success::<Option<String>>(first.run(thread_name(), Context::empty()).await);
    let on_second = success::<Option<String>>(second.run(thread_name(), Context::empty()).await);

    assert_eq!(on_first.as_deref(), Some("first-worker"));
    assert_eq!(on_second.as_deref(), Some("second-worker"));
    first.shutdown().await;
    second.shutdown().await;
}

#[test]
fn a_label_with_a_nul_byte_is_rejected() {
    let error = Worker::new("bad\0label").expect_err("thread names cannot hold NUL");
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[tokio::test]
async fn a_worker_runs_turns_in_fifo_order() {
    let (log, latch) = (Log::default(), Latch::new(false));
    let waiter = latch.wait().zip_right(record(&log, "waiter resumes"));
    let opener = record(&log, "opener opens")
        .zip_right(latch.open())
        .zip_right(Effect::yield_now())
        .zip_right(record(&log, "opener resumes"));
    let bystander = record(&log, "bystander runs");
    let forks = [waiter, opener, bystander].map(|effect| effect.fork(ForkOptions::new()));
    let program = Effect::all(forks, effect_rt::Concurrency::Sequential).flat_map(|fibers| {
        let fibers = fibers.take::<Vec<Value>>().unwrap_or_default();
        Effect::all(
            fibers.into_iter().map(|fiber| match fiber.take::<Arc<Fiber>>() {
                Ok(fiber) => fiber.join(),
                Err(defect) => Effect::die(defect),
            }),
            effect_rt::Concurrency::Sequential,
        )
    });

    let worker = Worker::new("fifo-worker").expect("starts");
    assert!(worker.run(program, Context::empty()).await.is_success());
    assert_eq!(
        entries(&log),
        vec!["opener opens", "bystander runs", "waiter resumes", "opener resumes"]
    );
    worker.shutdown().await;
}

#[tokio::test]
async fn dropping_a_run_future_interrupts_the_effect_and_finishes_its_finalizers() {
    let (log, entered, release) = (Log::default(), Gate::new(), Gate::new());
    let effect = entered
        .opening()
        .zip_right(Effect::never())
        .ensuring(record_release(&log, &release).zip_right(record(&log, "closed")));
    let worker = Worker::new("cancelled-worker").expect("starts");

    let running = worker.run(effect, Context::empty());
    let fiber = Arc::clone(running.fiber());
    entered.opened().await;
    drop(running);
    assert!(!fiber.is_done(), "the finalizer is still waiting for its release");

    release.open();
    assert!(failure(finished(&fiber).await).is_interrupted_only());
    assert_eq!(entries(&log), vec!["finalizer released", "closed"]);
    worker.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_interrupts_running_effects_without_blocking_the_caller() {
    let (log, entered, release) = (Log::default(), Gate::new(), Gate::new());
    let effect =
        entered.opening().zip_right(Effect::never()).ensuring(record_release(&log, &release));
    let worker = Worker::new("stopping-worker").expect("starts");
    let fiber = worker.run_fork(effect, Context::empty());
    entered.opened().await;

    // The gate opens on this thread only once `shutdown` yields to it.
    let opening = async {
        tokio::task::yield_now().await;
        release.open();
    };
    let ((), ()) = tokio::join!(worker.shutdown(), opening);

    assert!(failure(finished(&fiber).await).is_interrupted_only());
    assert_eq!(entries(&log), vec!["finalizer released"]);
}

#[tokio::test(flavor = "current_thread")]
async fn shutdown_waits_for_detached_fibers_to_finish_their_cleanup() {
    let (log, entered, cleaning, release) = (Log::default(), Gate::new(), Gate::new(), Gate::new());
    let cleanup = cleaning.opening().zip_right(record_release(&log, &release));
    let detached = entered.opening().zip_right(Effect::never()).ensuring(cleanup);
    let worker = Worker::new("detached-worker").expect("starts");
    let exit = worker.run(detached.fork_daemon(ForkOptions::new()), Context::empty()).await;
    let daemon = success::<Arc<Fiber>>(exit);
    entered.opened().await;

    let mut stopping = std::pin::pin!(worker.shutdown());
    tokio::select! {
        biased;
        () = &mut stopping => panic!("shutdown finished before the detached fiber's cleanup ran"),
        () = cleaning.opened() => {}
    }
    release.open();
    stopping.await;

    assert!(failure(finished(&daemon).await).is_interrupted_only());
    assert_eq!(entries(&log), vec!["finalizer released"]);
}

#[tokio::test]
async fn shutdown_is_idempotent_and_later_runs_fail_with_a_defect() {
    let worker = Worker::new("idempotent-worker").expect("starts");
    let other = worker.clone();
    tokio::join!(worker.shutdown(), other.shutdown());
    worker.shutdown().await;

    let exit = worker.run(crate::support::succeed(1_u8), Context::empty()).await;
    assert!(failure(exit).has_defect());
    let late = worker.run_fork(Effect::unit(), Context::empty());
    assert!(failure(finished(&late).await).has_defect());
}

/// Opens its gate when dropped, as thread-local values are when their thread exits.
struct OpenOnDrop(Gate);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

thread_local! {
    static ON_THREAD_EXIT: RefCell<Option<OpenOnDrop>> = const { RefCell::new(None) };
}

#[tokio::test]
async fn dropping_the_last_handle_stops_the_worker_thread() {
    let exited = Gate::new();
    let worker = Worker::new("dropped-worker").expect("starts");
    let watching = exited.clone();
    let install = Effect::from_fn(move || {
        ON_THREAD_EXIT.with(|guard| *guard.borrow_mut() = Some(OpenOnDrop(watching.clone())));
        Exit::unit()
    });
    assert!(worker.run(install, Context::empty()).await.is_success());

    let clone = worker.clone();
    drop(worker);
    assert!(clone.run(Effect::unit(), Context::empty()).await.is_success());
    drop(clone);
    exited.opened().await;
}
