//! A public-facade cart application with scoped services, retry, cleanup, and a FIFO worker.

use std::time::Duration;

use core_effect::prelude::*;

#[path = "cart_demo/cart.rs"]
mod cart;
use cart::{CartError, Checkout, app_layer, cancellation, load_cart, worker_turns};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let events = Ref::new(Vec::new());
    let attempts = Ref::new(0_usize);
    let runtime = ManagedRuntime::new(app_layer(&events, &attempts));
    let (cart_id, item_count) = runtime
        .run(Checkout(load_cart("42".into())).map(|cart| (cart.id, cart.items.len())))
        .await?;
    println!("happy path: cart {cart_id} has {item_count} items");
    println!(
        "retry recovery: inventory succeeded after {} attempts",
        attempts.get::<std::convert::Infallible, NoRequirements>().run().await?
    );
    let partial = provide_service!(cart::PricingConfig => cart::PricingConfig { currency: "EUR" }, in: load_cart("42".into()), remaining: [dyn cart::CartStore, dyn cart::InventoryClient]);
    let partial_layer = merge_layers!(dyn cart::CartStore => cart::store_layer(), dyn cart::InventoryClient => cart::inventory_layer(attempts.clone()));
    println!("partial provision: cart {}", partial.provide(partial_layer).run().await?.id);

    let receipt: Effect<&'static str> = scoped! {
        let receipt = yield_!(Effect::acquire_release(Effect::succeed("receipt"), |_, _| Effect::log_info("receipt released")));
        Ok(receipt)
    };
    println!("scoped resource: {}", receipt.run().await?);

    let queue = Queue::<u32>::new(2, QueueStrategy::Suspend);
    let delivered: Effect<u32, QueueError<std::convert::Infallible>> = effect! {
        let producer = yield_!(queue.offer(42).fork_child());
        let item = yield_!(queue.take());
        yield_!(producer.join());
        Ok(item)
    };
    println!("structured queue delivery: {}", delivered.run().await?);
    let raced = Effect::<u32>::succeed(42).race(Effect::never()).run().await?;
    println!("race winner: {raced}");
    let timeout = Effect::<(), CartError>::never().timeout(Duration::from_millis(1)).run().await;
    assert!(matches!(timeout, Err(RunError::Fail(CartError::TimedOut))));
    println!("timeout: typed deadline failure");

    cancellation(events.clone()).run().await?;
    println!(
        "cancellation cleanup: {:?}",
        events.get::<std::convert::Infallible, NoRequirements>().run().await?
    );

    let worker = Worker::new("cart-worker")?;
    let turns = worker.run(worker_turns()).await?;
    assert_eq!(turns, [0, 1, 2, 0, 1, 2]);
    println!("worker FIFO order: {turns:?}");
    worker.shutdown().await;
    println!("worker shutdown: complete");

    runtime.dispose().await;
    let released = events.get::<std::convert::Infallible, NoRequirements>().run().await?;
    assert_eq!(&released[released.len() - 2..], ["inventory released", "store released"]);
    println!("LIFO layer release: {released:?}");
    println!("graceful shutdown: complete");
    Ok(())
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;
    use core_effect::testing::{TestClock, effect_test};

    #[effect_test]
    fn cart_retry_and_cleanup_use_virtual_time() -> Effect<(), CartError> {
        effect! {
            let events = Ref::new(Vec::new());
            let attempts = Ref::new(0_usize);
            let layer = app_layer(&events, &attempts);
            let fiber = yield_!(load_cart("42".into()).provide(layer).fork_child());
            yield_!(TestClock::advance(Duration::from_millis(1)));
            assert_eq!(yield_!(attempts.get()), 2);
            yield_!(TestClock::advance(Duration::from_millis(1)));
            assert_eq!(yield_!(fiber.join()).items, ["coffee", "milk"]);
            assert_eq!(yield_!(events.get()), ["inventory released", "store released"]);
            yield_!(cancellation(events.clone()).map_error(|never| match never {}).widen());
            assert_eq!(yield_!(events.get()), ["inventory released", "store released", "interrupted", "cleanup complete"]);
            Ok(())
        }
    }
}
