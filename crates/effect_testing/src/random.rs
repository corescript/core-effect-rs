use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use effect_rt::{Random, SeededRandom};
use effect_std::{
    Context, Defect, Effect, Effectful, Layer, NoRequirements, Reference, references,
};

#[derive(Debug)]
struct Fed {
    u64s: VecDeque<u64>,
    f64s: VecDeque<f64>,
    bools: VecDeque<bool>,
}

/// A random generator whose draws a test decides: a seeded `SplitMix64` sequence, preceded by any
/// values fed to it.
///
/// Each kind of draw takes the values fed for it first, in order, then falls back to the seeded
/// sequence. [`run_effect_test`](crate::run_effect_test) installs one seeded with `0`, as
/// [`TestRandom::default`] is; [`TestRandom::layer`] installs another. Values are fed to the
/// running test's generator with effects such as [`TestRandom::feed_u64s`], or to a generator
/// at hand with [`TestRandom::feed_u64s_sync`] and its siblings.
#[derive(Clone)]
pub struct TestRandom {
    seeded: Arc<SeededRandom>,
    fed: Arc<Mutex<Fed>>,
}

impl TestRandom {
    /// A generator drawing the sequence `seed` determines.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let fed = Fed { u64s: VecDeque::new(), f64s: VecDeque::new(), bools: VecDeque::new() };
        Self { seeded: Arc::new(SeededRandom::new(seed)), fed: Arc::new(Mutex::new(fed)) }
    }

    /// A layer replacing the generator effects draw from with a new test generator seeded with
    /// `seed`.
    pub fn layer<E, In>(seed: u64) -> Layer<NoRequirements, E, In> {
        Layer::succeed_context(Self::new(seed).installed_in(&Context::empty()))
    }

    /// `context` with this generator as the one effects draw from.
    pub(crate) fn installed_in(
        &self,
        context: &Context<NoRequirements>,
    ) -> Context<NoRequirements> {
        context
            .with_reference::<references::Random>(Arc::new(self.clone()))
            .with_reference::<CurrentTestRandom>(Some(self.clone()))
    }

    /// Queues `values` as this generator's next integer draws.
    pub fn feed_u64s_sync(&self, values: impl IntoIterator<Item = u64>) {
        self.lock().u64s.extend(values);
    }

    /// Queues `values` as this generator's next float draws.
    pub fn feed_f64s_sync(&self, values: impl IntoIterator<Item = f64>) {
        self.lock().f64s.extend(values);
    }

    /// Queues `values` as this generator's next boolean draws.
    pub fn feed_bools_sync(&self, values: impl IntoIterator<Item = bool>) {
        self.lock().bools.extend(values);
    }

    /// Queues `values` as the next integer draws of the running test's generator.
    pub fn feed_u64s<E: Send + Sync + 'static, R: 'static>(
        values: impl IntoIterator<Item = u64>,
    ) -> Effect<(), E, R> {
        let values: Vec<u64> = values.into_iter().collect();
        Self::feed(move |random| random.feed_u64s_sync(values.iter().copied()))
    }

    /// Queues `values` as the next float draws of the running test's generator.
    pub fn feed_f64s<E: Send + Sync + 'static, R: 'static>(
        values: impl IntoIterator<Item = f64>,
    ) -> Effect<(), E, R> {
        let values: Vec<f64> = values.into_iter().collect();
        Self::feed(move |random| random.feed_f64s_sync(values.iter().copied()))
    }

    /// Queues `values` as the next boolean draws of the running test's generator.
    pub fn feed_bools<E: Send + Sync + 'static, R: 'static>(
        values: impl IntoIterator<Item = bool>,
    ) -> Effect<(), E, R> {
        let values: Vec<bool> = values.into_iter().collect();
        Self::feed(move |random| random.feed_bools_sync(values.iter().copied()))
    }

    fn feed<E: Send + Sync + 'static, R: 'static>(
        push: impl Fn(&Self) + Send + Sync + 'static,
    ) -> Effect<(), E, R> {
        let push = Arc::new(push);
        Effect::reference::<CurrentTestRandom>().flat_map(move |random| match random {
            Some(random) => {
                let push = Arc::clone(&push);
                Effect::sync(move || push(&random))
            }
            None => Effect::die(Defect::new("TestRandom was fed outside the test runtime")),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Fed> {
        self.fed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for TestRandom {
    /// A generator seeded with `0`, as the test runtime's is.
    fn default() -> Self {
        Self::new(0)
    }
}

impl Random for TestRandom {
    fn next_u64(&self) -> u64 {
        let fed = self.lock().u64s.pop_front();
        fed.unwrap_or_else(|| self.seeded.next_u64())
    }

    fn next_f64(&self) -> f64 {
        let fed = self.lock().f64s.pop_front();
        fed.unwrap_or_else(|| self.seeded.next_f64())
    }

    fn next_bool(&self) -> bool {
        let fed = self.lock().bools.pop_front();
        fed.unwrap_or_else(|| self.seeded.next_bool())
    }
}

impl fmt::Debug for TestRandom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TestRandom").field("fed", &*self.lock()).finish_non_exhaustive()
    }
}

/// The test generator of the running test, if any.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CurrentTestRandom;

impl Reference for CurrentTestRandom {
    type Value = Option<TestRandom>;
    const ID: &'static str = "effect/testing/TestRandom";

    fn default_value() -> Self::Value {
        None
    }
}
