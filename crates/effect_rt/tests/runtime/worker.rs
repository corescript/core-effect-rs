use std::cell::RefCell;
use std::io::ErrorKind;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context as TaskContext, Poll, Wake, Waker};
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

/// A latch a thread blocks on until the test releases it.
#[derive(Clone, Default)]
struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Release {
    fn open(&self) {
        let (released, changed) = &*self.0;
        *released.lock().unwrap_or_else(PoisonError::into_inner) = true;
        changed.notify_all();
    }

    fn wait(&self) {
        let (released, changed) = &*self.0;
        let mut released = released.lock().unwrap_or_else(PoisonError::into_inner);
        while !*released {
            released = changed.wait(released).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Releases its latch when dropped, so a failing test never leaves a thread, or the runtime
/// joining it, waiting.
struct ReleaseOnDrop(Release);

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Holds its thread's exit, as a slow thread-local destructor would: announces the exit, waits
/// for the release, then records that the thread is done.
struct HoldExit {
    exiting: Gate,
    release: Release,
    exited: Arc<AtomicBool>,
}

impl Drop for HoldExit {
    fn drop(&mut self) {
        self.exiting.open();
        self.release.wait();
        self.exited.store(true, Ordering::SeqCst);
    }
}

thread_local! {
    static HELD_EXIT: RefCell<Option<HoldExit>> = const { RefCell::new(None) };
}

#[tokio::test]
async fn every_shutdown_waits_until_the_worker_thread_has_exited() {
    let (exiting, release, exited) = (Gate::new(), Release::default(), Arc::default());
    let _release = ReleaseOnDrop(release.clone());
    let worker = Worker::new("joined-worker").expect("starts");
    let hold = (exiting.clone(), release.clone(), Arc::clone(&exited));
    let install = Effect::from_fn(move || {
        let (exiting, release, exited) = hold.clone();
        HELD_EXIT.with(|held| *held.borrow_mut() = Some(HoldExit { exiting, release, exited }));
        Exit::unit()
    });
    assert!(worker.run(install, Context::empty()).await.is_success());

    let other = worker.clone();
    let (mut first, mut second) = (pin!(worker.shutdown()), pin!(other.shutdown()));
    tokio::select! {
        biased;
        () = &mut first => panic!("a shutdown finished while the worker thread was still exiting"),
        () = &mut second => panic!("a shutdown finished while the worker thread was still exiting"),
        () = exiting.opened() => {}
    }
    tokio::select! {
        biased;
        () = &mut first => panic!("a shutdown finished while the worker thread was still exiting"),
        () = &mut second => panic!("a shutdown finished while the worker thread was still exiting"),
        () = std::future::ready(()) => {}
    }
    release.open();
    tokio::join!(first, second);

    assert!(exited.load(Ordering::SeqCst), "the worker thread finished exiting");
}

#[tokio::test]
async fn shutdown_on_the_workers_own_thread_returns_and_lets_the_caller_finish() {
    let log = Log::default();
    let worker = Worker::new("self-stopping-worker").expect("starts");
    let stopping = worker.clone();
    let stop_from_inside = Effect::from_future(move || {
        let worker = stopping.clone();
        async move {
            worker.shutdown().await;
            Exit::unit()
        }
    });
    let effect = stop_from_inside
        .zip_right(record(&log, "caller continues"))
        .uninterruptible()
        .ensuring(record(&log, "caller finalized"));

    let settled = tokio::time::timeout(PATIENCE, worker.run(effect, Context::empty())).await;
    assert!(settled.is_ok(), "the caller's run never settled");
    assert_eq!(entries(&log), vec!["caller continues", "caller finalized"]);
    let joined = tokio::time::timeout(PATIENCE, worker.shutdown()).await;
    assert!(joined.is_ok(), "an outside shutdown never joined the stopped worker");
}

#[tokio::test]
async fn effects_on_a_worker_can_run_local_tasks_on_its_thread() {
    let worker = Worker::new("local-worker").expect("starts");
    let local_work = Effect::from_future(|| async {
        let local = tokio::task::spawn_local(async {
            let shared = std::rc::Rc::new(41);
            (*shared + 1, thread::current().name().map(String::from))
        });
        match local.await {
            Ok(result) => Exit::Success(Value::owned(result)),
            Err(error) => Exit::die(effect_rt::Defect::new(error.to_string())),
        }
    });

    let exit = worker.run(local_work, Context::empty()).await;
    assert_eq!(success::<(i32, Option<String>)>(exit), (42, Some(String::from("local-worker"))));
    worker.shutdown().await;
}

#[tokio::test]
async fn work_started_from_outside_while_the_worker_drains_is_refused_at_once() {
    let (draining, release) = (Gate::new(), Gate::new());
    let worker = Worker::new("draining-worker").expect("starts");
    let probe = worker.run_fork(Effect::unit(), Context::empty());
    assert!(finished(&probe).await.is_success());
    let captured = probe.context();
    let watcher = worker.run_fork(Effect::never().ensuring(draining.opening()), Context::empty());
    let holding = worker.run_fork(release.wait().uninterruptible(), Context::empty());

    let mut stopping = pin!(worker.shutdown());
    tokio::select! {
        biased;
        () = &mut stopping => panic!("shutdown finished while a fiber was still draining"),
        () = draining.opened() => {}
    }
    let through_context = effect_rt::run_fork(Effect::never().uninterruptible(), captured);
    assert!(
        through_context.is_done(),
        "a fiber started through a captured context joined the drain"
    );
    assert!(failure(finished(&through_context).await).has_defect());
    let through_worker = worker.run_fork(Effect::unit(), Context::empty());
    assert!(failure(finished(&through_worker).await).has_defect());

    release.open();
    assert!(tokio::time::timeout(PATIENCE, stopping).await.is_ok(), "shutdown never finished");
    assert!(failure(finished(&holding).await).is_interrupted_only());
    assert!(failure(finished(&watcher).await).is_interrupted_only());
}

#[tokio::test]
async fn shutdown_admits_and_awaits_fibers_that_finalizers_fork_while_draining() {
    let (log, entered, forked, release) = (Log::default(), Gate::new(), Gate::new(), Gate::new());
    let child = release.wait().zip_right(record(&log, "child done")).uninterruptible();
    let finalizer = child.fork_daemon(ForkOptions::new()).zip_right(forked.opening());
    let effect = entered.opening().zip_right(Effect::never()).ensuring(finalizer);
    let worker = Worker::new("forking-finalizer-worker").expect("starts");
    let fiber = worker.run_fork(effect, Context::empty());
    entered.opened().await;

    let mut stopping = pin!(worker.shutdown());
    tokio::select! {
        biased;
        () = &mut stopping => panic!("shutdown finished before the finalizer forked"),
        () = forked.opened() => {}
    }
    release.open();
    assert!(tokio::time::timeout(PATIENCE, stopping).await.is_ok(), "shutdown never finished");
    assert!(failure(finished(&fiber).await).is_interrupted_only());
    assert_eq!(entries(&log), vec!["child done"]);
}

/// Wakes a parked thread.
struct Unpark(thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Runs `future` to completion on this thread, outside any runtime's scheduler.
fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = TaskContext::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park();
    }
}

#[tokio::test]
async fn shutdown_joins_the_worker_even_when_the_callers_runtime_refuses_blocking_work() {
    let worker = Worker::new("refused-join-worker").expect("starts");
    let other = worker.clone();
    let stopped = tokio::runtime::Builder::new_current_thread().build().expect("starts");
    let entering = stopped.handle().clone();
    stopped.shutdown_background();
    let (returned, first_returned) = tokio::sync::oneshot::channel();
    thread::spawn(move || {
        let _entered = entering.enter();
        block_on(worker.shutdown());
        returned.send(()).expect("the test is waiting");
    });

    let first = tokio::time::timeout(PATIENCE, first_returned).await;
    assert!(first.is_ok(), "a shutdown on a runtime refusing blocking work never returned");
    let later = tokio::time::timeout(PATIENCE, other.shutdown()).await;
    assert!(later.is_ok(), "a later shutdown never returned");
}

#[tokio::test]
async fn work_is_refused_from_the_moment_the_stop_is_requested() {
    let (entered, release) = (Gate::new(), Release::default());
    let _release = ReleaseOnDrop(release.clone());
    let worker = Worker::new("busy-stopping-worker").expect("starts");
    let probe = worker.run_fork(Effect::unit(), Context::empty());
    assert!(finished(&probe).await.is_success());
    let captured = probe.context();
    let (entering, holding) = (entered.clone(), release.clone());
    let busy = Effect::from_fn(move || {
        entering.open();
        holding.wait();
        Exit::unit()
    });
    let blocker = worker.run_fork(busy, Context::empty());
    entered.opened().await;

    // The worker thread is busy, so only the request itself can close admission.
    let mut stopping = pin!(worker.shutdown());
    tokio::select! {
        biased;
        () = &mut stopping => panic!("shutdown finished while the worker thread was busy"),
        () = std::future::ready(()) => {}
    }
    let through_worker = worker.run_fork(Effect::unit(), Context::empty());
    assert!(through_worker.is_done(), "a run started after the stop request was admitted");
    assert!(failure(finished(&through_worker).await).has_defect());
    let through_context = effect_rt::run_fork(Effect::unit(), captured);
    assert!(through_context.is_done(), "a fiber started after the stop request was admitted");
    assert!(failure(finished(&through_context).await).has_defect());

    release.open();
    assert!(tokio::time::timeout(PATIENCE, stopping).await.is_ok(), "shutdown never finished");
    assert!(blocker.is_done());
}

#[test]
fn a_shutdown_given_up_on_a_busy_blocking_pool_holds_back_no_later_shutdown() {
    let host = tokio::runtime::Runtime::new().expect("starts");
    let busy = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .expect("starts");
    let release = Release::default();
    let _release = ReleaseOnDrop(release.clone());
    let (worker, exited) = (Worker::new("busy-pool-worker").expect("starts"), Gate::new());
    let watching = exited.clone();
    let install = Effect::from_fn(move || {
        ON_THREAD_EXIT.with(|guard| *guard.borrow_mut() = Some(OpenOnDrop(watching.clone())));
        Exit::unit()
    });
    assert!(host.block_on(worker.run(install, Context::empty())).is_success());
    let (occupied, pool_busy) = std::sync::mpsc::channel();
    let holding = release.clone();
    drop(busy.spawn_blocking(move || {
        occupied.send(()).expect("the test is waiting");
        holding.wait();
    }));
    pool_busy.recv().expect("the blocking thread starts");

    // The first caller's join can only queue behind the busy blocking thread; then it gives up.
    let first = worker.clone();
    busy.block_on(async move {
        let mut giving_up = pin!(first.shutdown());
        tokio::select! {
            biased;
            () = &mut giving_up => panic!("a join ran on a blocking pool with no free thread"),
            () = exited.opened() => {}
        }
        tokio::select! {
            biased;
            () = &mut giving_up => panic!("a join ran on a blocking pool with no free thread"),
            () = std::future::ready(()) => {}
        }
    });

    let later = host.block_on(async { tokio::time::timeout(PATIENCE, worker.shutdown()).await });
    assert!(later.is_ok(), "a later shutdown waited for a join queued on another busy pool");
}

#[tokio::test]
async fn fibers_forked_while_draining_are_interrupted_so_shutdown_finishes() {
    let (entered, forked) = (Gate::new(), Arc::new(Mutex::new(None::<Arc<Fiber>>)));
    let keeping = Arc::clone(&forked);
    let finalizer = Effect::never().fork_daemon(ForkOptions::new()).flat_map(move |child| {
        match child.take::<Arc<Fiber>>() {
            Ok(child) => {
                *keeping.lock().unwrap_or_else(PoisonError::into_inner) = Some(child);
                Effect::unit()
            }
            Err(defect) => Effect::die(defect),
        }
    });
    let effect = entered.opening().zip_right(Effect::never()).ensuring(finalizer);
    let worker = Worker::new("forever-daemon-worker").expect("starts");
    let fiber = worker.run_fork(effect, Context::empty());
    entered.opened().await;

    let stopped = tokio::time::timeout(PATIENCE, worker.shutdown()).await;
    assert!(stopped.is_ok(), "shutdown waited forever for a fiber forked while draining");
    assert!(failure(finished(&fiber).await).is_interrupted_only());
    let child = forked.lock().unwrap_or_else(PoisonError::into_inner).take();
    let child = child.expect("the finalizer forked");
    assert!(failure(finished(&child).await).is_interrupted_only());
}
