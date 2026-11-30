//! The authoring and requirement macros from the packaged crates, used only through
//! `core_effect`, as an application that depends on the facade alone writes them.

use std::sync::{Arc, Mutex, PoisonError};

use core_effect::prelude::*;

#[service("consumer/Store")]
struct Store {
    carts: Vec<&'static str>,
}

#[service("consumer/Audit")]
struct Audit {
    entries: Arc<Mutex<Vec<String>>>,
}

#[environment]
struct AppEnv(Store, Audit);

#[derive(Debug, Clone, PartialEq, Eq)]
enum LoadCartError {
    NotFound(String),
}

#[effect_fn("loadCart", requires(Store, Audit))]
fn load_cart(id: String) -> Effect<&'static str, LoadCartError, R> {
    let audit = yield_!(Audit);
    audit.entries.lock().unwrap_or_else(PoisonError::into_inner).push(format!("load {id}"));
    let store = yield_!(Store);
    store.carts.iter().copied().find(|cart| *cart == id).ok_or(LoadCartError::NotFound(id))
}

fn audit(entries: &Arc<Mutex<Vec<String>>>) -> Audit {
    Audit { entries: Arc::clone(entries) }
}

fn store() -> Store {
    Store { carts: vec!["42"] }
}

#[tokio::test]
async fn an_environment_layer_runs_effect_fns_in_a_managed_runtime() {
    let entries = Arc::new(Mutex::new(Vec::new()));
    let layer: Layer<AppEnv> = AppEnv::layer(Store::layer(store()), Audit::layer(audit(&entries)));
    let runtime = ManagedRuntime::make(layer);

    assert_eq!(runtime.run(load_cart(String::from("42"))).await.ok(), Some("42"));
    assert!(matches!(
        runtime.run(load_cart(String::from("7"))).await,
        Err(RunError::Fail(LoadCartError::NotFound(id))) if id == "7"
    ));
    assert_eq!(*entries.lock().unwrap_or_else(PoisonError::into_inner), ["load 42", "load 7"]);
}

#[tokio::test]
async fn partial_provision_and_merged_layers_compose() {
    let entries = Arc::new(Mutex::new(Vec::new()));
    let needs_audit =
        provide_service!(Store => store(), in: load_cart(String::from("42")), remaining: [Audit]);
    let merged = merge_layers!(Store::layer(store()), Audit::layer(audit(&entries)));

    assert_eq!(needs_audit.provide_service(audit(&entries)).run().await.ok(), Some("42"));
    assert_eq!(load_cart(String::from("42")).provide(merged).run().await.ok(), Some("42"));
}

#[tokio::test]
async fn inline_bodies_capture_and_release() {
    let label = String::from("cart");
    let released = Arc::new(Mutex::new(false));
    let flag = Arc::clone(&released);
    let program: Effect<String> = scoped! { "inline",
        let id = yield_!(Effect::acquire_release(Effect::succeed(42), move |_, _| {
            let flag = Arc::clone(&flag);
            Effect::sync(move || *flag.lock().unwrap_or_else(PoisonError::into_inner) = true)
        }));
        Ok(format!("{label} {id}"))
    };

    assert_eq!(program.run().await.ok().as_deref(), Some("cart 42"));
    assert!(*released.lock().unwrap_or_else(PoisonError::into_inner));
    assert_eq!(label, "cart");
}
