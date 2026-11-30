use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// The source of random numbers effects draw from.
///
/// The running fiber's generator is the `effect/Random` reference
/// ([`references::RANDOM`](crate::references::RANDOM)); [`LiveRandom`] is the default, and a test
/// generator replaces it to make draws deterministic. Only [`Random::next_u64`] is required; the
/// other draws derive from it unless a generator overrides them.
pub trait Random: Send + Sync + 'static {
    /// A uniformly distributed 64-bit integer.
    fn next_u64(&self) -> u64;

    /// A uniformly distributed float in `0.0..1.0`, from the top 53 bits of
    /// [`next_u64`](Random::next_u64).
    fn next_f64(&self) -> f64 {
        (self.next_u64() >> 11) as f64 * UNIT_STEP
    }

    /// A fair coin: `true` when [`next_f64`](Random::next_f64) is above one half, as Effect's
    /// `Random.nextBoolean` decides.
    fn next_bool(&self) -> bool {
        self.next_f64() > 0.5
    }
}

/// The spacing of the 53-bit floats [`Random::next_f64`] produces: `2^-53`.
const UNIT_STEP: f64 = 1.0 / (1_u64 << 53) as f64;

/// A process-wide `SplitMix64` generator seeded from the operating system's hash keys.
///
/// It is fast and statistically sound, not cryptographically secure. Every `LiveRandom` handle
/// draws from the same sequence, so concurrent fibers never repeat each other's draws.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveRandom;

/// The `SplitMix64` increment: the odd integer closest to `2^64` divided by the golden ratio.
const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

static STATE: LazyLock<AtomicU64> =
    LazyLock::new(|| AtomicU64::new(RandomState::new().hash_one(SystemTime::now())));

impl Random for LiveRandom {
    fn next_u64(&self) -> u64 {
        mix(STATE.fetch_add(GOLDEN_GAMMA, Ordering::Relaxed).wrapping_add(GOLDEN_GAMMA))
    }
}

/// A `SplitMix64` generator with its own state, starting from `seed`: the same seed always
/// draws the same sequence, which makes it the generator for reproducible tests.
#[derive(Debug)]
pub struct SeededRandom {
    state: AtomicU64,
}

impl SeededRandom {
    /// A generator whose sequence is determined by `seed`.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self { state: AtomicU64::new(seed) }
    }
}

impl Random for SeededRandom {
    fn next_u64(&self) -> u64 {
        mix(self.state.fetch_add(GOLDEN_GAMMA, Ordering::Relaxed).wrapping_add(GOLDEN_GAMMA))
    }
}

/// The `SplitMix64` output function: a bijective avalanche of the generator state.
fn mix(state: u64) -> u64 {
    let mixed = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mixed ^ (mixed >> 31)
}

#[cfg(test)]
mod tests {
    use super::{LiveRandom, Random, SeededRandom, mix};

    struct Fixed(u64);

    impl Random for Fixed {
        fn next_u64(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn floats_span_the_unit_interval_without_reaching_one() {
        assert_eq!(Fixed(0).next_f64(), 0.0);
        assert!(Fixed(u64::MAX).next_f64() < 1.0);
        assert!(Fixed(u64::MAX).next_f64() > 0.999_999);
        assert_eq!(Fixed(1 << 63).next_f64(), 0.5);
    }

    #[test]
    fn coins_follow_the_float_draw() {
        assert!(!Fixed(1 << 63).next_bool());
        assert!(Fixed(u64::MAX).next_bool());
        assert!(!Fixed(0).next_bool());
    }

    #[test]
    fn a_seeded_generator_starts_the_reference_sequence() {
        assert_eq!(SeededRandom::new(0).next_u64(), 0xE220_A839_7B1D_CDAF);
    }

    #[test]
    fn splitmix_matches_its_reference_output() {
        // The first output of the reference SplitMix64 seeded with zero.
        assert_eq!(mix(0x9E37_79B9_7F4A_7C15), 0xE220_A839_7B1D_CDAF);
    }

    #[test]
    fn live_draws_stay_in_range_and_vary() {
        let random = LiveRandom;
        let draws: Vec<u64> = (0..1_000).map(|_| random.next_u64()).collect();
        assert!(draws.windows(2).any(|pair| pair[0] != pair[1]));
        assert!((0..1_000).map(|_| random.next_f64()).all(|value| (0.0..1.0).contains(&value)));
    }
}
