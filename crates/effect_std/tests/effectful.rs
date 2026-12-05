//! Shared combinators preserve scope, typed channels, and downstream extension points.

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use effect_std::prelude::*;

struct Custom(Effect<u32>);

impl Effectful for Custom {
    type Success = u32;
    type Failure = Infallible;
    type Requirements = NoRequirements;
    type Scope = Unscoped;

    fn into_effect(self) -> Effect<u32> {
        self.0
    }
}

struct CustomScoped(ScopedEffect<u32>);

impl Effectful for CustomScoped {
    type Success = u32;
    type Failure = Infallible;
    type Requirements = NoRequirements;
    type Scope = Scoped;
    fn into_effect(self) -> ScopedEffect<u32> {
        self.0
    }
}

fn acquired(log: &Arc<Mutex<Vec<&'static str>>>) -> ScopedEffect<u32> {
    let log = Arc::clone(log);
    Effect::acquire_release(Effect::succeed(20), move |_, _| {
        let log = Arc::clone(&log);
        Effect::sync(move || log.lock().unwrap().push("released"))
    })
}

#[test]
fn every_mixed_scope_chain_preserves_finalization() {
    for scoped_first in [false, true] {
        let log = Arc::new(Mutex::new(Vec::new()));
        let resource = acquired(&log);
        let chain: ScopedEffect<u32> = if scoped_first {
            resource.flat_map(|n| Effect::succeed(n + 22))
        } else {
            Effect::succeed(22).flat_map(move |n| resource.clone().map(move |r| n + r))
        };
        assert_eq!(Effect::scoped(chain).run_sync().unwrap(), 42);
        assert_eq!(*log.lock().unwrap(), ["released"]);
    }
}

#[test]
fn scoped_custom_effects_yield_and_scoped_pairs_release_both_resources() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let first = CustomScoped(acquired(&log));
    let second = acquired(&log);
    let pair: ScopedEffect<u32> = first.flat_map(move |n| second.clone().map(move |m| n + m + 2));
    assert_eq!(Effect::scoped(pair).run_sync().unwrap(), 42);
    assert_eq!(*log.lock().unwrap(), ["released", "released"]);
    let program: ScopedEffect<u32> = scoped_effect! {
        let n = yield_!(CustomScoped(acquired(&log)));
        Ok(n + 22)
    };
    assert_eq!(Effect::scoped(program).run_sync().unwrap(), 42);
    assert_eq!(*log.lock().unwrap(), ["released", "released", "released"]);
}

#[test]
fn scoped_recovery_retry_and_logging_use_shared_combinators() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&attempts);
    let flaky: ScopedEffect<u32, &'static str> = Effect::try_sync(move || {
        if counted.fetch_add(1, Ordering::SeqCst) == 0 { Err("busy") } else { Ok(21) }
    })
    .into();
    let composed = flaky.retry_n(1).map(|n| n * 2).annotate_logs("cart", 42).with_span("scoped");
    assert_eq!(Effect::scoped(composed).run_sync().unwrap(), 42);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn custom_effects_compose_and_yield_without_runtime_interop() {
    let mapped = Custom(Effect::succeed(20)).flat_map(|n| Custom(Effect::succeed(n + 2)));
    let program: Effect<u32> = effect! {
        let a = yield_!(Custom(Effect::succeed(20)));
        let b = yield_!(mapped);
        Ok(a + b)
    };
    assert_eq!(program.run_sync().unwrap(), 42);
    assert_eq!(
        Effect::all(
            [Custom(Effect::succeed(1)), Custom(Effect::succeed(2))],
            Concurrency::Sequential
        )
        .run_sync()
        .unwrap(),
        [1, 2]
    );
    assert_eq!(
        ManagedRuntime::new(Layer::<NoRequirements>::empty())
            .run_sync(Custom(Effect::succeed(42)))
            .unwrap(),
        42
    );
}

#[test]
fn lazy_fallback_runs_only_after_recoverable_failure() {
    let calls = Arc::new(AtomicUsize::new(0));
    for succeeds in [false, true] {
        let counted = Arc::clone(&calls);
        let initial: Effect<u32, &'static str> =
            if succeeds { Effect::succeed(42) } else { Effect::fail("busy") };
        let recovered: Effect<u32> = initial.or_else(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Effect::succeed(42)
        });
        assert_eq!(recovered.run_sync().unwrap(), 42);
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[derive(Debug)]
struct NonCloneError;
impl From<TimeoutError> for NonCloneError {
    fn from(_: TimeoutError) -> Self {
        Self
    }
}

#[tokio::test]
async fn timeout_accepts_non_clone_errors_and_scoped_effects() {
    let expired = Effect::<u32, NonCloneError>::never().timeout(Duration::ZERO).run().await;
    assert!(matches!(expired, Err(RunError::Fail(NonCloneError))));
    let scoped: ScopedEffect<u32> = Effect::succeed(42).into();
    assert_eq!(
        Effect::scoped(scoped.timeout_opt(Duration::from_secs(1))).run().await.unwrap(),
        Some(42)
    );
}

#[tokio::test]
async fn a_timeout_recipe_can_expire_on_every_run() {
    let timed = Effect::<u32>::never().timeout_opt(Duration::ZERO);
    for _ in 0..3 {
        assert_eq!(timed.clone().run().await.unwrap(), None);
    }
}

#[test]
fn run_errors_expose_their_underlying_sources() {
    let failed = Effect::<(), std::io::Error>::fail_sync(|| std::io::Error::other("denied"))
        .run_sync()
        .unwrap_err();
    let source = std::error::Error::source(&failed).unwrap();
    assert_eq!(source.downcast_ref::<std::io::Error>().unwrap().to_string(), "denied");
    let layer =
        RunError::<Infallible, std::io::Error>::Layer(Cause::fail(std::io::Error::other("layer")));
    assert!(
        std::error::Error::source(&layer)
            .unwrap()
            .downcast_ref::<Cause<std::io::Error>>()
            .is_some()
    );
    let defect: RunError<std::io::Error> = RunError::Defect(Cause::die(Defect::new("bug")));
    assert!(
        std::error::Error::source(&defect)
            .unwrap()
            .downcast_ref::<Cause<std::io::Error>>()
            .is_some()
    );
    let interrupted: RunError<std::io::Error> = RunError::Interrupted;
    assert!(std::error::Error::source(&interrupted).is_none());
}
