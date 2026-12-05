use std::convert::Infallible;
use std::sync::Arc;

use effect_std::{Context, Effect, Effectful, Layer, references};
use effect_testing::{TestRandom, run_effect_test};

fn draws(count: usize) -> Effect<Vec<u64>, Infallible> {
    let draws = (0..count).map(|_| Effect::random_u64());
    Effect::all(draws, effect_std::Concurrency::Sequential)
}

#[test]
fn a_seed_always_draws_the_same_sequence() {
    let seeded = |seed| run_effect_test(draws(5).provide(TestRandom::layer(seed)));

    assert_eq!(seeded(42), seeded(42));
    assert_ne!(seeded(42), seeded(43));
}

#[test]
fn the_test_runtime_draws_the_same_sequence_every_run() {
    assert_eq!(run_effect_test(draws(5)), run_effect_test(draws(5)));
}

#[test]
fn fed_integers_come_first_then_the_seeded_sequence_resumes() {
    let unfed = run_effect_test(draws(1).provide(TestRandom::layer(7)));
    let fed = TestRandom::feed_u64s([10, 20]).zip_right(draws(3)).provide(TestRandom::layer(7));

    assert_eq!(run_effect_test(fed), vec![10, 20, unfed[0]]);
}

#[test]
fn fed_floats_and_booleans_are_drawn_in_order() {
    let program: Effect<_, Infallible> = TestRandom::feed_f64s([0.25, 0.75])
        .zip_right(TestRandom::feed_bools([true, false]))
        .zip_right(Effect::random_f64().zip(Effect::random_f64()))
        .zip(Effect::random_bool().zip(Effect::random_bool()));

    assert_eq!(run_effect_test(program), ((0.25, 0.75), (true, false)));
}

#[test]
fn values_fed_without_an_effect_come_first() {
    let random = TestRandom::new(7);
    random.feed_u64s_sync([10, 20]);
    random.feed_f64s_sync([0.5]);
    random.feed_bools_sync([true]);
    let installed = Layer::succeed_context(
        Context::empty().with_reference::<references::Random>(Arc::new(random)),
    );
    let program: Effect<_, Infallible> = Effect::random_u64()
        .zip(Effect::random_u64())
        .zip(Effect::random_f64().zip(Effect::random_bool()))
        .provide(installed);

    assert_eq!(run_effect_test(program), ((10, 20), (0.5, true)));
}
