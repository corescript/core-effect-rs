//! Supervised fiber collections from the packaged `effect_std`.

use effect_std::{Effect, FiberMap, NoRequirements, RunError, ScopedEffect};

type Jobs = FiberMap<&'static str, u32, String>;

#[tokio::test]
async fn a_fiber_map_replaces_fibers_by_key_and_reports_failures() {
    let program: Effect<u32, String, NoRequirements> =
        Effect::scoped(Jobs::make().flat_map(|jobs: Jobs| {
            let latest = jobs
                .run("sync", Effect::never(), false)
                .zip_right(jobs.run("sync", Effect::succeed(2), false))
                .flat_map(|fiber| fiber.join());
            ScopedEffect::from(latest)
        }));
    assert_eq!(program.run().await.ok(), Some(2));

    let failing: Effect<(), String, NoRequirements> =
        Effect::scoped(Jobs::make().flat_map(|jobs: Jobs| {
            let joined = jobs
                .run("sync", Effect::fail(String::from("offline")), false)
                .zip_right(jobs.join());
            ScopedEffect::from(joined)
        }));
    assert!(matches!(failing.run().await, Err(RunError::Fail(error)) if error == "offline"));
}
