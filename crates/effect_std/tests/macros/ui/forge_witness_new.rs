use effect_std::{ServiceWitness, service};

#[service("ui/Store")]
struct Store;

fn main() {
    let _made = ServiceWitness::<Store>::new();
}
