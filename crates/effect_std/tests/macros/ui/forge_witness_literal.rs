use std::marker::PhantomData;

use effect_std::{ServiceWitness, service};

#[service("ui/Store")]
struct Store;

fn main() {
    let _literal: ServiceWitness<Store> = ServiceWitness { _private: (), _marker: PhantomData };
}
