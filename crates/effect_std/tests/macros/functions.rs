use std::convert::Infallible;
use std::sync::Arc;

use effect_std::prelude::*;
use effect_std::references;

use crate::support::{
    Labels, Log, Shouting, StartedSpans, entries, failure_spans, record, resource,
};

#[service("test/Inventory")]
struct Inventory {
    stock: Vec<(&'static str, u32)>,
}

impl Inventory {
    fn available(&self, item: &str) -> u32 {
        self.stock.iter().find(|(name, _)| *name == item).map_or(0, |(_, count)| *count)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ReserveError {
    OutOfStock(String),
}

#[effect_fn("reserve", requires(Inventory))]
fn reserve(item: String, quantity: u32) -> Effect<u32, ReserveError, R> {
    let inventory = yield_!(Inventory);
    let available = inventory.available(&item);
    if available < quantity {
        return Err(ReserveError::OutOfStock(item));
    }
    Ok(available - quantity)
}

fn inventory() -> Inventory {
    Inventory { stock: vec![("apple", 3)] }
}

#[tokio::test]
async fn an_effect_fn_returns_the_effect_its_body_describes() {
    let reserved = reserve(String::from("apple"), 2).provide_service(inventory());
    assert_eq!(reserved.run().await.ok(), Some(1));

    let short = reserve(String::from("pear"), 1).provide_service(inventory());
    assert!(matches!(
        short.run().await,
        Err(RunError::Fail(ReserveError::OutOfStock(item))) if item == "pear"
    ));
}

#[tokio::test]
async fn an_effect_fn_runs_inside_its_span() {
    let exit = reserve(String::from("pear"), 1).provide_service(inventory()).run_exit().await;
    assert_eq!(failure_spans(&exit), ["reserve"]);
}

#[effect_fn]
fn reject(item: String) -> Effect<(), ReserveError> {
    Err(ReserveError::OutOfStock(item))
}

#[effect_fn(requires(Inventory))]
fn reserve_all(item: String) -> Effect<u32, ReserveError, R> {
    let inventory = yield_!(Inventory);
    match inventory.available(&item) {
        0 => Err(ReserveError::OutOfStock(item)),
        available => Ok(available),
    }
}

#[tokio::test]
async fn a_bare_effect_fn_runs_inside_a_span_named_after_its_path() {
    let rejected = reject(String::from("pear")).run_exit().await;
    let reserved = reserve_all(String::from("pear")).provide_service(inventory()).run_exit().await;

    assert_eq!(failure_spans(&rejected), ["macros::functions::reject"]);
    assert_eq!(failure_spans(&reserved), ["macros::functions::reserve_all"]);
}

#[effect_fn(no_span)]
fn reject_quietly(item: String) -> Effect<(), ReserveError> {
    Err(ReserveError::OutOfStock(item))
}

#[effect_fn(no_span, requires(Inventory))]
fn reserve_all_quietly(item: String) -> Effect<u32, ReserveError, R> {
    let inventory = yield_!(Inventory);
    match inventory.available(&item) {
        0 => Err(ReserveError::OutOfStock(item)),
        available => Ok(available),
    }
}

#[tokio::test]
async fn an_effect_fn_without_a_span_runs_outside_any_span() {
    let rejected = reject_quietly(String::from("pear")).run_exit().await;
    let reserved =
        reserve_all_quietly(String::from("pear")).provide_service(inventory()).run_exit().await;

    assert!(failure_spans(&rejected).is_empty());
    assert!(failure_spans(&reserved).is_empty());
    let apples = reserve_all_quietly(String::from("apple")).provide_service(inventory());
    assert_eq!(apples.run().await.ok(), Some(3));
}

#[effect_fn(requires(dyn Labels))]
fn shout(name: &'static str) -> Effect<String, Infallible, R> {
    let labels = yield_!(dyn Labels);
    Ok(labels.label(name))
}

#[tokio::test]
async fn requires_takes_trait_services() {
    assert_eq!(
        shout("cart").provide(Shouting.into_layer()).run().await.ok().as_deref(),
        Some("CART")
    );
}

#[effect_fn(requires(Inventory))]
fn apples<R>() -> Effect<u32, Infallible, R>
where
    R: 'static,
{
    let inventory = yield_!(Inventory);
    Ok(inventory.available("apple"))
}

#[tokio::test]
async fn requires_bounds_an_environment_the_function_declares() {
    assert_eq!(apples().provide_service(inventory()).run().await.ok(), Some(3));
}

#[effect_fn]
fn countdown(mut from: u32, log: Log) -> Effect<Vec<u32>> {
    let mut seen = Vec::new();
    while from > 0 {
        seen.push(from);
        from -= 1;
        yield_!(record(&log, format!("{from} left")));
    }
    Ok(seen)
}

#[tokio::test]
async fn parameters_are_cloned_for_every_run() {
    let log = Log::default();
    let effect = countdown(2, Arc::clone(&log));

    assert_eq!(effect.clone().run().await.ok(), Some(vec![2, 1]));
    assert_eq!(effect.run().await.ok(), Some(vec![2, 1]));
    assert_eq!(entries(&log), ["1 left", "0 left", "1 left", "0 left"]);
}

#[effect_fn("open")]
fn open(log: Log, name: &'static str) -> ScopedEffect<&'static str, String> {
    let opened = yield_!(resource(&log, name));
    yield_!(record(&log, format!("opened {opened}")));
    Ok(opened)
}

#[effect_fn]
fn open_bare(log: Log) -> ScopedEffect<&'static str, String> {
    let opened = yield_!(resource(&log, "socket"));
    Ok(opened)
}

#[tokio::test]
async fn the_tracer_sees_the_spans_of_effect_fns_returning_scoped_effects() {
    let (log, tracer) = (Log::default(), Arc::new(StartedSpans::default()));
    let program = Effect::scoped(open(Arc::clone(&log), "file"))
        .zip(Effect::scoped(open_bare(Arc::clone(&log))))
        .locally::<references::Tracer>(tracer.clone());

    assert_eq!(program.run().await.ok(), Some(("file", "socket")));
    assert_eq!(tracer.names(), ["open", "macros::functions::open_bare"]);
}

#[tokio::test]
async fn an_effect_fn_returning_a_scoped_effect_acquires_into_its_callers_scope() {
    let log = Log::default();
    let program = Effect::scoped(open(Arc::clone(&log), "file")).zip_left(record(&log, "closed"));

    assert_eq!(program.run().await.ok(), Some("file"));
    assert_eq!(entries(&log), ["acquire file", "opened file", "release file", "closed"]);
}

#[derive(Clone)]
struct Pricing {
    rate: u32,
}

impl Pricing {
    #[effect_fn]
    fn quote(&self, quantity: u32) -> Effect<u32> {
        let counted = yield_!(Effect::succeed(quantity));
        Ok(counted * self.rate)
    }

    #[effect_fn]
    fn discounted(self: Arc<Self>, quantity: u32) -> Effect<u32> {
        let full = yield_!(self.quote(quantity));
        Ok(full - full / 10)
    }
}

#[tokio::test]
async fn methods_see_a_clone_of_their_receiver_on_every_run() {
    let quote = {
        let pricing = Pricing { rate: 10 };
        pricing.quote(3)
    };
    assert_eq!(quote.clone().run().await.ok(), Some(30));
    assert_eq!(quote.run().await.ok(), Some(30));

    let discounted = Arc::new(Pricing { rate: 10 }).discounted(10);
    assert_eq!(discounted.run().await.ok(), Some(90));
}

#[tokio::test]
async fn a_bare_effect_fn_method_names_its_span_without_its_type() {
    let tracer = Arc::new(StartedSpans::default());
    let quote = Pricing { rate: 2 }.quote(3).locally::<references::Tracer>(tracer.clone());

    assert_eq!(quote.run().await.ok(), Some(6));
    assert_eq!(tracer.names(), ["macros::functions::quote"]);
}
