//! Pure trampoline throughput: 1,000,000 synchronous steps through an `effect!` body, an
//! effect generator, and a `flat_map` loop, against a plain Tokio task awaiting as many ready
//! futures.
//!
//! Run with `mise run bench`. Each case runs five times on a multi-threaded runtime; the fastest
//! run is reported, since slower ones measure the machine rather than the code.

use std::hint::black_box;
use std::time::{Duration, Instant};

use effect_std::{Effect, Effectful, effect};

const STEPS: u32 = 1_000_000;
const RUNS: usize = 5;

fn generator() -> Effect<u64> {
    Effect::generator(|y| async move {
        let mut total = 0;
        for step in 0..u64::from(STEPS) {
            total += y.run(Effect::succeed(black_box(step))).await;
        }
        Ok(total)
    })
}

fn effect_macro() -> Effect<u64> {
    effect! {
        let mut total = 0;
        for step in 0..u64::from(STEPS) {
            total += yield_!(Effect::succeed(black_box(step)));
        }
        Ok(total)
    }
}

fn flat_map_loop(step: u64, total: u64) -> Effect<u64> {
    if step == u64::from(STEPS) {
        return Effect::succeed(total);
    }
    Effect::succeed(black_box(step)).flat_map(move |value| flat_map_loop(step + 1, total + value))
}

async fn tokio_baseline() -> u64 {
    let task = tokio::spawn(async {
        let mut total = 0;
        for step in 0..u64::from(STEPS) {
            total += std::future::ready(black_box(step)).await;
        }
        total
    });
    task.await.unwrap_or_default()
}

async fn fastest<F: Future<Output = u64>>(mut run: impl FnMut() -> F) -> Duration {
    let mut best = Duration::MAX;
    for _ in 0..RUNS {
        let started = Instant::now();
        assert_eq!(run().await, u64::from(STEPS) * u64::from(STEPS - 1) / 2);
        best = best.min(started.elapsed());
    }
    best
}

fn report(case: &str, elapsed: Duration) {
    let steps_per_second = f64::from(STEPS) / elapsed.as_secs_f64();
    println!(
        "{case:<24} {:>9.2} ms  {:>8.1} M steps/s",
        elapsed.as_secs_f64() * 1e3,
        steps_per_second / 1e6
    );
}

fn main() {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build();
    let Ok(runtime) = runtime else {
        eprintln!("the benchmark needs a Tokio runtime");
        return;
    };
    runtime.block_on(async {
        println!("{STEPS} pure steps, best of {RUNS}:");
        report(
            "effect!",
            fastest(|| async { effect_macro().run().await.unwrap_or_default() }).await,
        );
        report(
            "Effect::generator",
            fastest(|| async { generator().run().await.unwrap_or_default() }).await,
        );
        report(
            "flat_map loop",
            fastest(|| async { flat_map_loop(0, 0).run().await.unwrap_or_default() }).await,
        );
        report("tokio::spawn baseline", fastest(tokio_baseline).await);
    });
}
