use effect_std::prelude::*;

#[effect_fn("load", no_span)]
fn load() -> Effect<u8> {
    Ok(1)
}

fn main() {
    let _ = load();
}
