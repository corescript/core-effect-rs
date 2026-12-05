use effect_std::prelude::*;

fn connection() -> ScopedEffect<u8> {
    Effect::acquire_release(Effect::succeed(1), |_, _| Effect::unit())
}

fn main() {
    let _program: Effect<u8> = effect! {
        let value = yield_!(connection());
        Ok(value)
    };
}
