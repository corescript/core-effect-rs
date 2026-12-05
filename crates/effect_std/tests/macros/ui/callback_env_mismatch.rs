use std::convert::Infallible;

use effect_std::prelude::*;

#[service]
struct Store;

fn main() {
    let _waiting: Effect<u8> = Effect::async_callback(|_resume| {
        let cancel: Effect<(), Infallible, Single<Store>> = Store::use_sync(|_store: &Store| ());
        Some(cancel)
    });
}
