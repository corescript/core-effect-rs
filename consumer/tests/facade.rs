//! `core_effect` re-exports the workspace crates; these paths are its contract.

use std::sync::Arc;

use core_effect::prelude::*;

struct Greeter {
    greeting: &'static str,
}

impl Service for Greeter {
    const ID: &'static str = "consumer/Greeter";
}

fn greet<R: Has<Greeter>>(name: &'static str) -> Effect<String, std::convert::Infallible, R> {
    Effect::generator(move |y| async move {
        let greeter: Arc<Greeter> = y.service::<Greeter>().await;
        Ok(format!("{}, {name}", greeter.greeting))
    })
}

#[tokio::test]
async fn the_prelude_is_enough_to_write_and_run_a_program() {
    let program = greet("Ada").provide_service(Greeter { greeting: "Hello" });
    let repeated = program.repeat(Schedule::recurs(1).map(|meta| meta.input));
    assert_eq!(repeated.run().await.ok().as_deref(), Some("Hello, Ada"));
}

#[test]
fn each_crate_is_reachable_through_its_documented_path() {
    let typed: core_effect::std::Effect<u8> = core_effect::Effect::succeed(1);
    let raw: core_effect::rt::RawEffect = typed.into_raw();
    let exit = core_effect::rt::run_sync(raw, core_effect::rt::RawContext::empty());
    assert!(exit.is_success());
}
