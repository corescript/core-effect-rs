use effect_std::prelude::*;

#[service("ui/Store")]
struct Store;

#[effect_fn(requires(Store))]
fn load() -> Effect<u8, std::convert::Infallible, R> {
    let _store = yield_!(Store);
    Ok(1)
}

fn main() {
    let _ = load().run_sync();
}
