use effect_std::{ServiceWitness, service};

#[service]
trait Store: Send + Sync {}

fn main() {
    let _made = ServiceWitness::<dyn Store>::new();
}
