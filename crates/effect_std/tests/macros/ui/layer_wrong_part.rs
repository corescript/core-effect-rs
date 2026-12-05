use effect_std::prelude::*;

#[service("ui/Store")]
struct Store;

#[service("ui/Logger")]
struct Logger;

#[layer]
struct AppLayer(Store, Logger);

fn main() {
    let _layer: Layer<AppLayer> = AppLayer::layer(Logger::layer(Logger), Logger::layer(Logger));
}
