use std::convert::Infallible;
use std::sync::Arc;

use effect_std::references::MaxOpsBeforeYield;
use effect_std::{Context, Effect, Has, NoRequirements, Reference, Service, Single};

struct Greeter {
    greeting: &'static str,
}

impl Service for Greeter {
    const ID: &'static str = "test/Greeter";
}

struct RetryBudget;

impl Reference for RetryBudget {
    type Value = u32;
    const ID: &'static str = "test/RetryBudget";

    fn default_value() -> u32 {
        3
    }
}

fn greet<R: Has<Greeter>>(name: &'static str) -> Effect<String, Infallible, R> {
    Effect::service::<Greeter>()
        .map(move |greeter: Arc<Greeter>| format!("{}, {name}", greeter.greeting))
}

#[tokio::test]
async fn providing_a_service_satisfies_a_generic_requirement() {
    let program: Effect<String> = greet("Ada").provide_service(Greeter { greeting: "Hello" });
    assert_eq!(program.run().await.ok().as_deref(), Some("Hello, Ada"));
}

#[tokio::test]
async fn providing_a_context_satisfies_its_environment() {
    let context = Context::make(Greeter { greeting: "Hi" });
    assert_eq!(context.get::<Greeter>().greeting, "Hi");

    let program: Effect<String> = greet::<Single<Greeter>>("Grace").provide_context(context);
    assert_eq!(program.run().await.ok().as_deref(), Some("Hi, Grace"));
}

#[tokio::test]
async fn effects_that_need_nothing_widen_into_any_environment() {
    let plain: Effect<u8> = Effect::succeed(1);
    let widened: Effect<(u8, String), Infallible, Single<Greeter>> =
        plain.widen().zip(greet("Linus"));
    let program = widened.provide_service(Greeter { greeting: "Hey" });

    assert_eq!(program.run().await.ok(), Some((1, String::from("Hey, Linus"))));
}

#[tokio::test]
async fn references_read_their_default_unless_the_context_sets_them() {
    let read: Effect<u32> = Effect::reference::<RetryBudget>();
    assert_eq!(read.run().await.ok(), Some(3));

    let context = Context::empty().with_reference::<RetryBudget>(5);
    assert_eq!(context.get_reference::<RetryBudget>(), 5);
    let overridden: Effect<u32, Infallible, NoRequirements> =
        Effect::reference::<RetryBudget>().provide_context(context);
    assert_eq!(overridden.run().await.ok(), Some(5));
}

#[tokio::test]
async fn built_in_references_have_effect_defaults() {
    let read: Effect<usize> = Effect::reference::<MaxOpsBeforeYield>();
    assert_eq!(read.run().await.ok(), Some(2048));
}

/// An environment proving it provides a greeter, as `#[environment]` generates.
struct Greeted {
    greeter: effect_std::ServiceWitness<Greeter>,
}

impl Has<Greeter> for Greeted {
    fn witness(&self) -> effect_std::ServiceWitness<Greeter> {
        self.greeter
    }
}

#[tokio::test]
async fn contramap_env_moves_a_concrete_effect_into_an_environment_that_proves_its_services() {
    let concrete: Effect<String, Infallible, Single<Greeter>> = greet("Ada");
    let lifted: Effect<String, Infallible, Greeted> =
        concrete.contramap_env(|env: &Greeted| Single::from(env.witness()));

    let greeter: effect_std::Layer<Single<Greeter>> =
        effect_std::Layer::succeed(Greeter { greeting: "Welcome" });
    let environment = effect_std::Layer::from_parts(
        Greeted { greeter: greeter.witness() },
        vec![greeter.into_raw()],
    );
    let program = lifted.provide(environment);
    assert_eq!(program.run().await.ok().as_deref(), Some("Welcome, Ada"));
}
