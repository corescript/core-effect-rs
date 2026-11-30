use std::any::Any;
use std::sync::Arc;

use crate::context::Reference;
use crate::effect::Effect;

impl<A, E, R> Effect<A, E, R>
where
    A: Send + 'static,
    E: Send + Sync + 'static,
    R: 'static,
{
    /// Runs `self` with the reference `Ref` set to `value`, restoring the previous value when
    /// `self` ends.
    ///
    /// Works for any [`Reference`]: the built-in ones in [`references`](crate::references), such
    /// as the clock or the minimum log level, and an application's own. Fibers forked inside
    /// inherit the value.
    ///
    /// ```
    /// use effect_std::{Effect, LogLevel, references::MinimumLogLevel};
    ///
    /// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
    /// let level: Effect<LogLevel> = Effect::reference::<MinimumLogLevel>();
    /// let both = level.clone().locally::<MinimumLogLevel>(LogLevel::Debug).zip(level);
    /// assert_eq!(both.run().await.ok(), Some((LogLevel::Debug, LogLevel::Info)));
    /// # });
    /// ```
    #[must_use]
    pub fn locally<Ref: Reference>(self, value: Ref::Value) -> Self {
        let value: Arc<dyn Any + Send + Sync> = Arc::new(value);
        Self::from_raw_unchecked(
            self.into_raw().locally(move |context| context.insert(Ref::ID, Arc::clone(&value))),
        )
    }
}
