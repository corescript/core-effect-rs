use std::ops::Range;
use std::sync::Arc;

use effect_rt::Defect;

use crate::effect::Effect;
use crate::references;

impl<E, R> Effect<(), E, R>
where
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Draws a uniformly distributed `u64` from the context's
    /// [`Random`](crate::references::Random) generator.
    #[must_use]
    pub fn random_u64() -> Effect<u64, E, R> {
        Self::random_with(|random| random.next_u64())
    }

    /// Draws a uniformly distributed float in `0.0..1.0` from the context's
    /// [`Random`](crate::references::Random) generator.
    #[must_use]
    pub fn random_f64() -> Effect<f64, E, R> {
        Self::random_with(|random| random.next_f64())
    }

    /// Draws a fair coin from the context's [`Random`](crate::references::Random) generator.
    #[must_use]
    pub fn random_bool() -> Effect<bool, E, R> {
        Self::random_with(|random| random.next_bool())
    }

    /// Draws a `u64` in `range` from one [`random_u64`](Effect::random_u64) draw, scaled so the
    /// smallest draw gives `range.start` and the largest `range.end - 1`. An empty range dies
    /// with a defect.
    #[must_use]
    pub fn random_range(range: Range<u64>) -> Effect<u64, E, R> {
        let Range { start, end } = range;
        if start >= end {
            return Effect::die(Defect::new(format!(
                "cannot draw from the empty range {start}..{end}"
            )));
        }
        Self::random_u64().map(move |draw| start + scale_below(draw, end - start))
    }

    fn random_with<A: Send + 'static>(
        draw: impl Fn(&dyn effect_rt::Random) -> A + Send + Sync + 'static,
    ) -> Effect<A, E, R> {
        Self::reference::<references::Random>()
            .map(move |random: Arc<dyn effect_rt::Random>| draw(&*random))
    }
}

/// Maps a uniform 64-bit `draw` onto `0..bound` by the high half of their product.
fn scale_below(draw: u64, bound: u64) -> u64 {
    ((u128::from(draw) * u128::from(bound)) >> 64) as u64
}
