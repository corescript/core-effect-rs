use effect_std::{Effect, Effectful, LogLevel, Reference, references::MinimumLogLevel};

use crate::support::{Observed, Plain, on_child};

struct RetryBudget;

impl Reference for RetryBudget {
    type Value = u32;
    const ID: &'static str = "test/RetryBudget";

    fn default_value() -> u32 {
        3
    }
}

fn budget<E: Send + Sync + 'static>() -> Effect<u32, E> {
    Effect::reference::<RetryBudget>()
}

#[tokio::test]
async fn locally_sets_a_reference_for_the_wrapped_effect_only() {
    let program: Plain<(u32, u32)> = budget().locally::<RetryBudget>(7).zip(budget());
    assert_eq!(program.run().await.ok(), Some((7, 3)));
}

#[tokio::test]
async fn locally_restores_the_reference_when_the_effect_fails() {
    let failing: Plain<u32, &str> = Effect::fail("boom").locally::<RetryBudget>(7);
    let program: Plain<u32> = failing.catch(|_| budget());
    assert_eq!(program.run().await.ok(), Some(3));
}

#[tokio::test]
async fn the_innermost_local_value_wins_and_children_inherit_it() {
    let program: Plain<u32> = on_child(budget())
        .flat_map(|(_, exit)| Effect::from_exit(exit))
        .locally::<RetryBudget>(9)
        .locally::<RetryBudget>(1);
    assert_eq!(program.run().await.ok(), Some(9));
}

#[tokio::test]
async fn locally_scopes_the_minimum_log_level() {
    let observed = Observed::new();
    let program: Plain<()> = Effect::log_debug("shown")
        .locally::<MinimumLogLevel>(LogLevel::Debug)
        .zip_right(Effect::log_debug("hidden"));

    assert_eq!(observed.run(program).await.ok(), Some(()));
    assert_eq!(observed.logger.messages(), ["shown"]);
}
