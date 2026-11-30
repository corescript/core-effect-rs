use effect_std::prelude::*;

fn main() {
    let _program: Effect<u8> = scoped! {
        let value: u8 = yield_!(Some(1_u8));
        Ok(value)
    };
}
