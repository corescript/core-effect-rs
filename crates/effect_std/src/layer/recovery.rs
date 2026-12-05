use std::sync::Arc;

use effect_rt::{Cause as RawCause, Context as RawContext, Layer as RawLayer};

use super::Layer;
use crate::Effectful;
use crate::cause::Cause;
use crate::context::Context;
use crate::convert::{cause_from_shared_raw, fail_once, succeed_once, typed};
use crate::effect::Effect;
use crate::schedule::Schedule;

impl<Out, E, In> Layer<Out, E, In>
where
    Out: 'static,
    E: Clone + Send + Sync + 'static,
    In: 'static,
{
    fn recover<E2>(
        self,
        handler: impl Fn(Cause<E>) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        let (inner, handler) = (self.raw, Arc::new(handler));
        Layer::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let (handler, memo, scope) = (Arc::clone(&handler), memo.clone(), scope.clone());
            inner.build(&memo, &scope).catch_cause(move |cause| {
                handler(cause_from_shared_raw(cause)).raw.build(&memo, &scope)
            })
        }))
    }

    /// Builds the layer again after each typed failure while `schedule` recurs, waiting its
    /// delays on the context's clock; each attempt builds the layer anew rather than replaying
    /// the failure it shares. Fails with the last error once the schedule ends.
    pub fn retry<X: Send + 'static>(self, schedule: Schedule<X, E, E, In>) -> Self {
        let attempt = self.raw.fresh();
        Self::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let built = attempt.build(memo, scope);
            let owned = built.catch_cause(|cause| fail_once(cause_from_shared_raw::<E>(cause)));
            Effect::<RawContext, E, In>::from_raw_unchecked(owned)
                .retry(schedule.clone())
                .into_raw()
        }))
    }

    /// Transforms the layer's typed failures with `f`.
    pub fn map_error<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> E2 + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        let f = Arc::new(f);
        self.recover(move |cause| {
            let f = Arc::clone(&f);
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(cause.clone().map_error(|error| f(error)))
            }))
        })
    }

    /// Recovers from any failure with the layer `f` builds from the cause.
    pub fn catch_cause<E2>(
        self,
        f: impl Fn(Cause<E>) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        self.recover(f)
    }

    /// Recovers from a typed failure with the layer `f` builds from the first error; causes
    /// with a defect are not recovered.
    pub fn catch<E2: Send + Sync + 'static>(
        self,
        f: impl Fn(E) -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        self.recover(move |cause| {
            if cause.has_failure()
                && !cause.has_defect()
                && let Ok(error) = cause.clone().into_error()
            {
                return f(error);
            }
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(crate::effect::reject_failures::<E, E2>(cause.clone()))
            }))
        })
    }

    /// Builds `that` instead after a typed failure; causes with a defect are not recovered.
    ///
    /// `that` is built eagerly, before it is known whether the layer fails; use
    /// [`Layer::or_else`] to construct the fallback only after a failure.
    pub fn or<E2: Send + Sync + 'static>(self, that: Layer<Out, E2, In>) -> Layer<Out, E2, In> {
        let that = that.raw;
        self.catch(move |_| Layer::from_raw_unchecked(that.clone()))
    }

    /// Builds the layer `fallback` returns instead after a typed failure; causes with a defect
    /// are not recovered. `fallback` runs only when the layer fails, each time it fails.
    pub fn or_else<E2: Send + Sync + 'static>(
        self,
        fallback: impl Fn() -> Layer<Out, E2, In> + Send + Sync + 'static,
    ) -> Layer<Out, E2, In> {
        self.catch(move |_| fallback())
    }

    /// Turns typed failures into defects, so the layer cannot fail.
    pub fn or_die<E2: Send + Sync + 'static>(self) -> Layer<Out, E2, In> {
        self.recover(|cause| {
            Layer::from_raw_unchecked(RawLayer::new(move |_, _| {
                fail_once(crate::effect::reject_failures::<E, E2>(cause.clone()))
            }))
        })
    }

    /// Runs the effect `f` builds from the built services, then provides them.
    pub fn tap<X>(
        self,
        f: impl Fn(&Context<Out>) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let (inner, f) = (self.raw, Arc::new(f));
        Self::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let f = Arc::clone(&f);
            inner.build(memo, scope).flat_map(typed(move |context: RawContext| {
                f(&Context::from_raw_unchecked(context.clone()))
                    .into_raw()
                    .zip_right(succeed_once(context))
            }))
        }))
    }

    /// Runs the effect `f` builds from the cause when the layer fails, then fails as before.
    pub fn tap_cause<X>(
        self,
        f: impl Fn(&Cause<E>) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let (inner, f) = (self.raw, Arc::new(f));
        Self::from_raw_unchecked(RawLayer::new(move |memo, scope| {
            let f = Arc::clone(&f);
            inner.build(memo, scope).catch_cause(move |raw: RawCause| {
                let cause = cause_from_shared_raw::<E>(raw);
                f(&cause).into_raw().zip_right(fail_once(cause))
            })
        }))
    }

    /// Runs the effect `f` builds from the first typed error when the layer fails, then fails as
    /// before.
    pub fn tap_error<X: Send + 'static>(
        self,
        f: impl Fn(&E) -> Effect<X, E, In> + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        self.tap_cause(move |cause| match cause.first_error() {
            Some(error) => f(error).discard(),
            None => Effect::unit(),
        })
    }
}
