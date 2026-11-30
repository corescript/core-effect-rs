use effect_std::prelude::*;

#[service("ui/Store")]
struct Store;

#[service("ui/Logger")]
struct Logger;

#[environment]
struct AppEnv(Store, Logger);

fn main() {
    let _layer: Layer<AppEnv> = AppEnv::layer(Logger::layer(Logger), Logger::layer(Logger));
}
