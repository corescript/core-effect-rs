use effect_std::prelude::*;

#[service("ui/Store")]
struct Store;

#[service("ui/Logger")]
struct Logger;

#[effect_fn(requires(Store, Logger))]
fn load() -> Effect<u8, std::convert::Infallible, R> {
    let _store = yield_!(Store);
    let _logger = yield_!(Logger);
    Ok(1)
}

fn main() {
    let _ = load().provide(merge_layers!(Store::layer(Store))).run_sync();
}
