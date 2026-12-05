use effect_std::{Effect, Effectful, RunError};

use crate::support::{Draws, Seeded, with_random};

#[test]
fn the_default_generator_draws_varied_floats_in_the_unit_interval() {
    let draw: Effect<f64> = Effect::random_f64();
    let floats: Vec<f64> = (0..1_000).filter_map(|_| draw.clone().run_sync().ok()).collect();
    assert_eq!(floats.len(), 1_000);
    assert!(floats.iter().all(|value| (0.0..1.0).contains(value)));
    assert!(floats.windows(2).any(|pair| pair[0] != pair[1]));
}

#[test]
fn draws_come_from_the_context_generator() {
    let pair: Effect<(u64, u64)> = Effect::random_u64().zip(Effect::random_u64());
    let drawn = pair.provide_context(with_random(Draws::of(&[5, 7]))).run_sync();
    assert_eq!(drawn.ok(), Some((5, 7)));
}

#[test]
fn floats_and_coins_derive_from_integer_draws() {
    let draws = |draw: u64| {
        let both: Effect<(f64, bool)> = Effect::random_f64().zip(Effect::random_bool());
        both.provide_context(with_random(Draws::of(&[draw]))).run_sync().ok()
    };
    assert_eq!(draws(0), Some((0.0, false)));
    assert_eq!(draws(1 << 63), Some((0.5, false)));
    let Some((highest, heads)) = draws(u64::MAX) else { panic!("drawing cannot fail") };
    assert!(highest < 1.0 && highest > 0.999_999 && heads);
}

#[test]
fn ranges_map_the_extreme_draws_to_their_ends() {
    let in_range = |draw: u64| {
        let drawn: Effect<u64> = Effect::random_range(10..20);
        drawn.provide_context(with_random(Draws::of(&[draw]))).run_sync().ok()
    };
    assert_eq!(in_range(0), Some(10));
    assert_eq!(in_range(1 << 63), Some(15));
    assert_eq!(in_range(u64::MAX), Some(19));
}

#[test]
fn ranged_draws_stay_in_range_for_any_seed() {
    let ranges = [0..1, 3..4, 0..10, 1_000..1_007, 0..u64::MAX, u64::MAX - 2..u64::MAX];
    for range in ranges {
        for seed in 0..200 {
            let drawn: Effect<u64> = Effect::random_range(range.clone());
            let value = drawn.provide_context(with_random(Seeded::new(seed))).run_sync().ok();
            assert!(value.is_some_and(|value| range.contains(&value)), "{value:?} in {range:?}");
        }
    }
}

#[test]
fn an_empty_range_dies() {
    let drawn: Effect<u64> = Effect::random_range(5..5);
    assert!(matches!(drawn.run_sync(), Err(RunError::Defect(_))));
}
