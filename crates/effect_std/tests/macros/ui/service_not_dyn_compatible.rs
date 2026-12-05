use effect_std::service;

#[service]
trait Codec: Send + Sync {
    fn decode<T: Default>(&self, bytes: &[u8]) -> T;
}

fn main() {}
