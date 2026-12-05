use std::future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use effect_std::runtime::RawAwaitInsideEffectGenDefect;
use effect_std::{Effect, Effectful, RunError, TypeMismatchDefect};

#[derive(Debug, PartialEq, Eq)]
enum CheckoutError {
    Empty,
    Store(&'static str),
}

fn load_items(store_up: bool) -> Effect<Vec<u32>, &'static str> {
    if store_up { Effect::succeed(vec![10, 20]) } else { Effect::fail("store down") }
}

fn checkout(store_up: bool) -> Effect<u32, CheckoutError> {
    Effect::generator(move |y| async move {
        let items = y.run(load_items(store_up).map_error(CheckoutError::Store)).await;
        if items.is_empty() {
            return Err(CheckoutError::Empty);
        }
        let mut total = 0;
        for item in items {
            total += y.run(Effect::succeed(item)).await;
        }
        Ok(total)
    })
}

#[tokio::test]
async fn generators_run_rust_control_flow_over_yielded_effects() {
    assert_eq!(checkout(true).run().await.ok(), Some(30));
}

#[tokio::test]
async fn a_failed_yield_ends_the_generator_with_that_failure() {
    assert!(matches!(
        checkout(false).run().await,
        Err(RunError::Fail(CheckoutError::Store("store down")))
    ));
}

#[tokio::test]
async fn a_failed_yield_drops_the_generator_locals() {
    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&dropped);
    let effect: Effect<(), &str> = Effect::generator(move |y| {
        let flag = Flag(Arc::clone(&observed));
        async move {
            let _flag = flag;
            y.run(Effect::<(), _>::fail("stop")).await;
            Ok(())
        }
    });

    assert!(effect.run().await.is_err());
    assert!(dropped.load(Ordering::SeqCst));
}

#[tokio::test]
async fn awaiting_a_plain_future_in_a_generator_is_a_defect() {
    let effect: Effect<()> = Effect::generator(|_y| async {
        future::pending::<()>().await;
        Ok(())
    });

    let Err(RunError::Defect(cause)) = effect.run().await else { panic!("expected a defect") };
    assert!(
        cause.defects().any(|defect| defect.payload::<RawAwaitInsideEffectGenDefect>().is_some())
    );
    assert!(cause.defects().all(|defect| defect.payload::<TypeMismatchDefect>().is_none()));
}
