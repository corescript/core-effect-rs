use effect_std::prelude::*;

#[service("ui/Store")]
struct Store;

#[service("ui/Logger")]
struct Logger;

#[service("ui/Analytics")]
struct Analytics;

#[effect_fn(requires(Store, Logger, Analytics))]
fn checkout() -> Effect<u8, std::convert::Infallible, R> {
    let _store = yield_!(Store);
    let _logger = yield_!(Logger);
    let _analytics = yield_!(Analytics);
    Ok(1)
}

fn main() {
    let needs_logger = provide_service!(Store => Store, in: checkout(), remaining: [Logger]);
    let _ = needs_logger.provide_service(Logger).run_sync();
}
