use std::fmt;
use std::time::Duration;

use core_effect::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Cart {
    pub id: String,
    pub items: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CartError {
    NotFound(String),
    Busy,
    TimedOut,
}

impl fmt::Display for CartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "cart {id} was not found"),
            Self::Busy => f.write_str("inventory is busy"),
            Self::TimedOut => f.write_str("cart operation timed out"),
        }
    }
}
impl std::error::Error for CartError {}
impl From<TimeoutError> for CartError {
    fn from(_: TimeoutError) -> Self {
        Self::TimedOut
    }
}

#[service]
pub(super) trait CartStore: Send + Sync {
    fn find(&self, id: &str) -> Effect<Option<Cart>, CartError>;
}

#[service]
pub(super) trait InventoryClient: Send + Sync {
    fn reserve(&self) -> Effect<(), CartError>;
}

#[service("shop/PricingConfig")]
#[derive(Clone)]
pub(super) struct PricingConfig {
    pub currency: &'static str,
}

#[layer]
pub(super) struct AppLayer(dyn CartStore, dyn InventoryClient, PricingConfig);

#[derive(Clone)]
struct MemoryCartStore {
    carts: Ref<Vec<Cart>>,
}
impl CartStore for MemoryCartStore {
    fn find(&self, id: &str) -> Effect<Option<Cart>, CartError> {
        let id = id.to_owned();
        self.carts.get().map(move |carts| carts.into_iter().find(|cart| cart.id == id))
    }
}

#[derive(Clone)]
struct TransientInventory {
    attempts: Ref<usize>,
}
impl InventoryClient for TransientInventory {
    fn reserve(&self) -> Effect<(), CartError> {
        self.attempts
            .update_and_get(|count| count + 1)
            .try_map(|attempt| if attempt < 3 { Err(CartError::Busy) } else { Ok(()) })
    }
}

pub(super) fn app_layer(
    events: &Ref<Vec<&'static str>>,
    attempts: &Ref<usize>,
) -> Layer<AppLayer, CartError> {
    let store_events = events.clone();
    let store = MemoryCartStore {
        carts: Ref::new(vec![Cart {
            id: "42".into(),
            items: vec!["coffee".into(), "milk".into()],
        }]),
    };
    let store = MemoryCartStore::layer_scoped(Effect::acquire_release(
        Effect::succeed(store),
        move |_, _| {
            store_events
                .update(|events| {
                    let mut events = events.clone();
                    events.push("store released");
                    events
                })
                .discard()
        },
    ));
    let inventory_events = events.clone();
    let inventory = TransientInventory { attempts: attempts.clone() };
    let inventory = TransientInventory::layer_scoped(Effect::acquire_release(
        Effect::succeed(inventory),
        move |_, _| {
            inventory_events
                .update(|events| {
                    let mut events = events.clone();
                    events.push("inventory released");
                    events
                })
                .discard()
        },
    ));
    AppLayer::layer(store, inventory, PricingConfig { currency: "USD" }.into_layer())
}

pub(super) fn store_layer() -> Layer<Single<dyn CartStore>, CartError> {
    MemoryCartStore {
        carts: Ref::new(vec![Cart {
            id: "42".into(),
            items: vec!["coffee".into(), "milk".into()],
        }]),
    }
    .into_layer()
}

pub(super) fn inventory_layer(
    attempts: Ref<usize>,
) -> Layer<Single<dyn InventoryClient>, CartError> {
    TransientInventory { attempts }.into_layer()
}

#[effect_fn(requires(dyn CartStore, dyn InventoryClient, PricingConfig))]
pub(super) fn load_cart(id: String) -> Effect<Cart, CartError, R> {
    let store = yield_!(dyn CartStore);
    let inventory = yield_!(dyn InventoryClient);
    let config = yield_!(PricingConfig);
    let cart = yield_!(store.find(&id).widen());
    let cart = cart.ok_or_else(|| CartError::NotFound(id.clone()))?;
    yield_!(
        inventory
            .reserve()
            .retry(Schedule::recurs(2).add_delay(|_| Effect::succeed(Duration::from_millis(1))))
            .widen()
    );
    yield_!(Effect::log_info(format!("loaded cart {} ({})", cart.id, config.currency)));
    Ok(cart)
}

pub(super) struct Checkout(pub Effect<Cart, CartError, AppLayer>);
impl Effectful for Checkout {
    type Success = Cart;
    type Failure = CartError;
    type Requirements = AppLayer;
    type Scope = Unscoped;
    fn into_effect(self) -> Effect<Cart, CartError, AppLayer> {
        self.0
    }
}

pub(super) fn cancellation(events: Ref<Vec<&'static str>>) -> Effect<()> {
    effect! {
        let started = Deferred::<()>::new();
        let interrupted = events.clone();
        let fiber = yield_!(started.succeed(()).zip_right(Effect::<()>::never())
            .on_interrupt(move |_| interrupted.update(|entries| { let mut entries = entries.clone(); entries.push("interrupted"); entries }))
            .ensuring(Effect::yield_now().zip_right(events.update(|entries| { let mut entries = entries.clone(); entries.push("cleanup complete"); entries })))
            .fork_child());
        yield_!(started.wait());
        let exit = yield_!(fiber.interrupt());
        assert!(exit.has_interruption());
        Ok(())
    }
}

pub(super) fn worker_turns() -> Effect<Vec<usize>> {
    effect! {
        let order = Ref::new(Vec::new());
        yield_!(Effect::for_each(0..3, |index| {
            let order = order.clone();
            effect! {
                yield_!(order.update(move |entries| { let mut entries = entries.clone(); entries.push(index); entries }));
                yield_!(Effect::yield_now());
                yield_!(order.update(move |entries| { let mut entries = entries.clone(); entries.push(index); entries }));
                Ok(())
            }
        }, Concurrency::Unbounded));
        Ok(yield_!(order.get()))
    }
}
