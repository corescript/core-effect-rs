use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use effect_rt::{
    Concurrency, Context, Effect, Exit, Fiber, FifoScheduler, ForkOptions, Latch, Scheduler, Value,
    references,
};

use crate::support::{Log, PATIENCE, entries, failure, finished, record, success};

/// A context whose fibers run on `scheduler`.
fn on(scheduler: &FifoScheduler) -> Context {
    let scheduler: Arc<dyn Scheduler> = Arc::new(scheduler.clone());
    Context::empty().insert(references::SCHEDULER, Arc::new(scheduler))
}

/// A scheduler whose driver runs as a task of the current Tokio runtime.
fn driven() -> FifoScheduler {
    let (scheduler, driver) = FifoScheduler::new();
    drop(tokio::spawn(driver.drive()));
    scheduler
}

/// Forks every effect in order, then waits for each.
fn fork_all_and_join(effects: Vec<Effect>) -> Effect {
    let forks = effects.into_iter().map(|effect| effect.fork(ForkOptions::new()));
    Effect::all(forks, Concurrency::Sequential).flat_map(|fibers| {
        let fibers = fibers.take::<Vec<Value>>().unwrap_or_default();
        let joins = fibers.into_iter().map(|fiber| match fiber.take::<Arc<Fiber>>() {
            Ok(fiber) => fiber.join(),
            Err(defect) => Effect::die(defect),
        });
        Effect::all(joins, Concurrency::Sequential)
    })
}

async fn run_on(scheduler: &FifoScheduler, effect: Effect) -> Exit {
    let running = effect_rt::run(effect, on(scheduler));
    tokio::time::timeout(PATIENCE, running).await.expect("the effect never finished")
}

// A multi-threaded Tokio runtime puts a task woken by the task it is running into its LIFO slot,
// ahead of tasks already queued; fibers on a FIFO scheduler still take their turns in wake order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_woken_fiber_runs_after_the_fibers_already_ready() {
    let (log, latch) = (Log::default(), Latch::new(false));
    let waiter = latch.wait().zip_right(record(&log, "waiter resumes"));
    let opener = record(&log, "opener opens")
        .zip_right(latch.open())
        .zip_right(Effect::yield_now())
        .zip_right(record(&log, "opener resumes"));
    let bystander = record(&log, "bystander runs");

    let scheduler = driven();
    let exit = run_on(&scheduler, fork_all_and_join(vec![waiter, opener, bystander])).await;

    assert!(exit.is_success());
    assert_eq!(
        entries(&log),
        vec!["opener opens", "bystander runs", "waiter resumes", "opener resumes"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn yielding_fibers_take_strict_turns() {
    let log = Log::default();
    let turns = |name: [&'static str; 3]| {
        record(&log, name[0])
            .zip_right(Effect::yield_now())
            .zip_right(record(&log, name[1]))
            .zip_right(Effect::yield_now())
            .zip_right(record(&log, name[2]))
    };
    let fibers =
        vec![turns(["a1", "a2", "a3"]), turns(["b1", "b2", "b3"]), turns(["c1", "c2", "c3"])];

    let scheduler = driven();
    assert!(run_on(&scheduler, fork_all_and_join(fibers)).await.is_success());
    assert_eq!(entries(&log), vec!["a1", "b1", "c1", "a2", "b2", "c2", "a3", "b3", "c3"]);
}

#[tokio::test(flavor = "current_thread")]
async fn until_idle_waits_for_every_task_to_park_or_finish() {
    let (log, latch) = (Log::default(), Latch::new(false));
    let busy = |name: &'static str| {
        (0..100)
            .fold(Effect::unit(), |steps, _| steps.zip_right(Effect::yield_now()))
            .zip_right(record(&log, name))
            .zip_right(latch.wait())
    };
    let scheduler = driven();
    let first = effect_rt::run_fork(busy("first parked"), on(&scheduler));
    let second = effect_rt::run_fork(busy("second parked"), on(&scheduler));

    let idle = tokio::time::timeout(PATIENCE, scheduler.until_idle(u64::MAX)).await;
    assert!(matches!(idle, Ok(Ok(()))));
    assert_eq!(entries(&log), vec!["first parked", "second parked"]);
    assert_eq!(scheduler.active_tasks(), 0);

    assert!(latch.open_sync());
    assert!(finished(&first).await.is_success() && finished(&second).await.is_success());
}

#[tokio::test(flavor = "current_thread")]
async fn a_fiber_waiting_for_idleness_sees_the_others_park() {
    let (log, latch) = (Log::default(), Latch::new(false));
    let parks = record(&log, "parked").zip_right(latch.wait());
    let scheduler = driven();
    let waiting = scheduler.clone();
    let until_idle = Effect::from_future(move || {
        let scheduler = waiting.clone();
        async move {
            match scheduler.until_idle(u64::MAX).await {
                Ok(()) => Exit::unit(),
                Err(busy) => Exit::die(effect_rt::Defect::new(busy.to_string())),
            }
        }
    });
    let program = parks
        .clone()
        .fork(ForkOptions::new())
        .zip_right(parks.fork(ForkOptions::new()))
        .zip_right(until_idle)
        .zip_right(record(&log, "idle"))
        .zip_right(latch.open());

    assert!(run_on(&scheduler, program).await.is_success());
    assert_eq!(entries(&log), vec!["parked", "parked", "idle"]);
}

fn spin() -> Effect {
    Effect::yield_now().flat_map(|_| spin())
}

#[tokio::test(flavor = "current_thread")]
async fn until_idle_gives_up_when_a_task_never_parks() {
    let scheduler = driven();
    let spinning = effect_rt::run_fork(spin(), on(&scheduler));

    let idle = tokio::time::timeout(PATIENCE, scheduler.until_idle(1_000)).await;
    let busy = idle.expect("until_idle gave up in time").expect_err("a spinning fiber never parks");
    assert_eq!(busy.turns(), 1_000);

    spinning.interrupt_fork(None);
    assert!(failure(finished(&spinning).await).is_interrupted_only());
}

#[tokio::test(flavor = "current_thread")]
async fn a_scheduler_whose_driver_stopped_starts_no_fibers() {
    let (scheduler, driver) = FifoScheduler::new();
    drop(driver);

    let fiber = effect_rt::run_fork(Effect::unit(), on(&scheduler));
    assert!(failure(finished(&fiber).await).has_defect());
}

#[tokio::test(flavor = "current_thread")]
async fn a_driver_runs_on_a_local_set_of_a_current_thread_runtime() {
    let (scheduler, driver) = FifoScheduler::new();
    let local = tokio::task::LocalSet::new();
    let exit = local
        .run_until(async move {
            drop(tokio::task::spawn_local(driver.drive()));
            run_on(&scheduler, Effect::yield_now().zip_right(crate::support::succeed(7_u8))).await
        })
        .await;

    assert_eq!(success::<u8>(exit), 7);
}

/// Starts a task on `scheduler` that marks `ran` when it runs.
fn mark(scheduler: &FifoScheduler, ran: &Arc<AtomicBool>) {
    let ran = Arc::clone(ran);
    let task = Box::pin(async move { ran.store(true, Ordering::SeqCst) });
    assert!(scheduler.spawn(task).is_ok(), "the driver is running");
}

// The driver runs on its own thread while this one spawns a task the moment the previous task
// has run, as the driver is about to find itself idle, and then waits for quiescence.
#[test]
fn quiescence_is_never_reported_before_a_task_spawned_earlier_runs() {
    let (scheduler, driver) = FifoScheduler::new();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let driving = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("starts");
        runtime.block_on(async move {
            tokio::select! {
                () = driver.drive() => {}
                _ = stopped => {}
            }
        });
    });
    let runtime = tokio::runtime::Builder::new_current_thread().build().expect("starts");
    runtime.block_on(async {
        for round in 0..20_000 {
            let previous = Arc::new(AtomicBool::new(false));
            mark(&scheduler, &previous);
            while !previous.load(Ordering::SeqCst) {
                std::hint::spin_loop();
            }
            let next = Arc::new(AtomicBool::new(false));
            mark(&scheduler, &next);
            assert!(scheduler.until_idle(u64::MAX).await.is_ok(), "the scheduler settles");
            assert!(
                next.load(Ordering::SeqCst),
                "round {round}: quiescence reported while a task was still ready"
            );
        }
    });
    drop(stop);
    driving.join().expect("the driver thread stops");
}

/// Records when it is dropped.
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_parked_task_that_kept_no_waker_lives_until_its_driver_stops() {
    let (scheduler, driver) = FifoScheduler::new();
    let dropped = Arc::new(AtomicBool::new(false));
    let flag = DropFlag(Arc::clone(&dropped));
    let parked = Box::pin(async move {
        let _flag = flag;
        std::future::pending::<()>().await;
    });
    assert!(scheduler.spawn(parked).is_ok(), "the driver is running");
    let driving = tokio::spawn(driver.drive());

    assert!(scheduler.until_idle(u64::MAX).await.is_ok(), "the task parks");
    assert!(!dropped.load(Ordering::SeqCst), "an unfinished task was dropped while its driver ran");
    driving.abort();
    assert!(driving.await.is_err_and(|error| error.is_cancelled()));
    assert!(dropped.load(Ordering::SeqCst), "the stopped driver drops its unfinished tasks");
}

#[test]
fn a_stopped_driver_leaves_no_active_tasks() {
    let (scheduler, driver) = FifoScheduler::new();
    assert!(scheduler.spawn(Box::pin(async {})).is_ok(), "the driver has not stopped");
    assert_eq!(scheduler.active_tasks(), 1);

    drop(driver);
    assert_eq!(scheduler.active_tasks(), 0);
}
