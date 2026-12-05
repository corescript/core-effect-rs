use effect_std::prelude::*;

fn connection() -> ScopedEffect<u8> {
    Effect::acquire_release(Effect::succeed(1), |_, _| Effect::unit())
}

async fn run_everywhere() {
    let _ = connection().run().await;
    let runtime = ManagedRuntime::new(Layer::<NoRequirements>::empty());
    let _ = runtime.run(connection()).await;
    if let Ok(worker) = Worker::new("ui") {
        let _ = worker.run(connection()).await;
    }
}

fn main() {
    drop(run_everywhere());
}
