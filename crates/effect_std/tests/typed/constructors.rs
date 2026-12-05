use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::{Effect, Effectful, Exit, RunError};

use crate::support::{Gate, Log, entries, record};

#[tokio::test]
async fn succeed_runs_again_with_a_fresh_clone() {
    let effect: Effect<String, Infallible> = Effect::succeed(String::from("cart"));
    assert_eq!(effect.clone().run().await.ok().as_deref(), Some("cart"));
    assert_eq!(effect.run().await.ok().as_deref(), Some("cart"));
}

#[tokio::test]
async fn succeed_once_moves_a_value_out_once() {
    struct Socket(u16);
    let effect: Effect<Socket> = Effect::succeed_once(Socket(8080));

    assert_eq!(effect.clone().run().await.map(|socket| socket.0).ok(), Some(8080));
    assert!(matches!(effect.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn sync_recomputes_each_run_and_panics_become_defects() {
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let effect: Effect<usize> = Effect::sync(move || counted.fetch_add(1, Ordering::SeqCst) + 1);
    assert_eq!(effect.clone().run().await.ok(), Some(1));
    assert_eq!(effect.run().await.ok(), Some(2));

    let panicking: Effect<u8> = Effect::sync(|| panic!("invariant broken"));
    let Err(RunError::Defect(cause)) = panicking.run().await else { panic!("expected a defect") };
    assert_eq!(cause.defects().next().map(|defect| defect.message()), Some("invariant broken"));
}

#[tokio::test]
async fn results_options_and_exits_become_effects() {
    let ok: Effect<u8, &str> = Effect::from_result(Ok(1));
    let err: Effect<u8, &str> = Effect::from_result(Err("bad"));
    let some: Effect<u8, &str> = Effect::from_option(Some(2), || "absent");
    let none: Effect<u8, &str> = Effect::from_option(None, || "absent");
    let exit: Effect<u8, &str> = Effect::from_exit(Exit::fail("exited"));

    assert_eq!(ok.run().await.ok(), Some(1));
    assert!(matches!(err.run().await, Err(RunError::Fail("bad"))));
    assert_eq!(some.run().await.ok(), Some(2));
    assert!(matches!(none.run().await, Err(RunError::Fail("absent"))));
    assert!(matches!(exit.run().await, Err(RunError::Fail("exited"))));
}

#[tokio::test]
async fn futures_become_effects() {
    let value: Effect<u8> = Effect::from_future(|| async { 7 });
    let failure: Effect<u8, String> =
        Effect::from_try_future(|| async { Err(String::from("offline")) });

    assert_eq!(value.run().await.ok(), Some(7));
    assert!(matches!(failure.run().await, Err(RunError::Fail(error)) if error == "offline"));
}

#[tokio::test]
async fn async_callbacks_resume_the_effect() {
    let effect: Effect<&str, String> = Effect::async_callback(|resume| {
        std::thread::spawn(move || resume.succeed("called back"));
        None::<Effect<(), Infallible>>
    });
    assert_eq!(effect.run().await.ok(), Some("called back"));
}

#[tokio::test]
async fn interrupting_an_async_callback_runs_its_canceler() {
    let log = Log::default();
    let registered = Gate::new();
    let pending = Arc::new(std::sync::Mutex::new(None));
    let (canceler_log, signal, holder) = (log.clone(), registered.clone(), Arc::clone(&pending));
    let effect: Effect<u8> = Effect::async_callback(move |resume| {
        *holder.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(resume);
        signal.open();
        Some(record::<Infallible, effect_std::NoRequirements>(&canceler_log, "canceled"))
    });
    let fiber = effect.run_fork();
    registered.opened().await;

    let interrupted = fiber.interrupt::<Infallible, effect_std::NoRequirements>().run().await;
    assert!(interrupted.is_ok_and(|exit| exit.has_interruption()));
    assert_eq!(entries(&log), vec!["canceled"]);
}

#[tokio::test]
async fn an_async_callback_dropped_without_resuming_is_a_defect() {
    let effect: Effect<u8> = Effect::async_callback(|_resume| None::<Effect<(), Infallible>>);
    assert!(matches!(effect.run().await, Err(RunError::Defect(_))));
}

#[tokio::test]
async fn transformations_compose_in_order() {
    let log = Log::default();
    let effect: Effect<(u8, &str), String> = Effect::succeed(2_u8)
        .map(|n| n * 10)
        .flat_map(|n| Effect::succeed(n + 1))
        .try_map(|n| if n > 0 { Ok(n) } else { Err(String::from("negative")) })
        .tap({
            let log = log.clone();
            move |_| record(&log, "tapped")
        })
        .zip(Effect::succeed("label"))
        .zip_left(record(&log, "after zip"));

    assert_eq!(effect.run().await.ok(), Some((21, "label")));
    assert_eq!(entries(&log), vec!["tapped", "after zip"]);
}

#[tokio::test]
async fn flatten_runs_the_inner_effect() {
    let nested: Effect<Effect<u8>> = Effect::succeed(Effect::succeed(3));
    assert_eq!(nested.flatten().run().await.ok(), Some(3));
}

#[test]
fn run_sync_runs_pure_effects_and_rejects_asynchronous_ones() {
    let pure: Effect<u8> = Effect::succeed(4).map(|n| n * 2);
    assert_eq!(pure.run_sync().ok(), Some(8));

    let waiting: Effect<()> = Effect::sleep(std::time::Duration::from_millis(1));
    assert!(matches!(waiting.run_sync(), Err(RunError::Defect(_))));
}
