use effect_std::service;

#[service]
trait Repository<T>: Send + Sync {
    fn find(&self, id: u32) -> Option<T>;
}

fn main() {}
