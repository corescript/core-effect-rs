use effect_std::prelude::*;

struct Counter {
    start: u32,
}

impl Counter {
    fn next(&self) -> Effect<u32> {
        effect! { Ok(self.start + 1) }
    }
}

fn main() {
    let _ = Counter { start: 1 }.next();
}
