use effect_std::prelude::*;

fn main() {
    let _value = yield_!(Effect::<u8>::succeed(1));
}
