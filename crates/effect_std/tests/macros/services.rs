use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use effect_std::prelude::*;

use crate::support::{Log, entries, record};

#[service("test/Settings")]
#[derive(Debug, Clone, PartialEq, Eq)]
struct Settings {
    retries: u32,
}

#[service("test/Mode")]
enum Mode {
    Fast,
    Careful,
}

fn retries<R: Has<Settings>>() -> Effect<u32, Infallible, R> {
    Settings::get().map(|settings: Arc<Settings>| settings.retries)
}

#[test]
fn a_service_is_identified_by_the_attribute_argument() {
    assert_eq!(<Settings as Service>::ID, "test/Settings");
    assert_eq!(<Mode as Service>::ID, "test/Mode");
}

#[tokio::test]
async fn get_reads_the_service_from_the_environment() {
    let program = retries().provide_service(Settings { retries: 3 });
    assert_eq!(program.run().await.ok(), Some(3));
}

#[tokio::test]
async fn use_effect_and_use_sync_derive_from_the_service() {
    fn doubled<R: Has<Settings>>() -> Effect<u32, String, R> {
        Settings::use_effect(|settings: Arc<Settings>| Effect::succeed(settings.retries * 2))
    }
    fn careful<R: Has<Mode>>() -> Effect<bool, String, R> {
        Mode::use_sync(|mode: &Mode| matches!(mode, Mode::Careful))
    }

    assert_eq!(doubled().provide_service(Settings { retries: 4 }).run().await.ok(), Some(8));
    assert_eq!(careful().provide_service(Mode::Fast).run().await.ok(), Some(false));
    assert_eq!(careful().provide_service(Mode::Careful).run().await.ok(), Some(true));
}

#[tokio::test]
async fn helpers_fit_any_failure_type_and_environment() {
    let program: Effect<u32, String, Single<Settings>> = effect! {
        let settings = yield_!(Settings::get());
        let retries = yield_!(Settings::use_sync(|settings: &Settings| settings.retries));
        Ok(settings.retries + retries)
    };
    assert_eq!(program.provide_service(Settings { retries: 2 }).run().await.ok(), Some(4));
}

#[tokio::test]
async fn layer_helpers_build_the_service() {
    assert_eq!(
        retries().provide(Settings::layer(Settings { retries: 1 })).run().await.ok(),
        Some(1)
    );

    let builds = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&builds);
    let layer = Settings::layer_effect(Effect::sync(move || Settings {
        retries: u32::try_from(counted.fetch_add(1, Ordering::SeqCst)).unwrap_or(u32::MAX) + 5,
    }));
    let twice = retries().zip(retries()).provide(layer);
    assert_eq!(twice.run().await.ok(), Some((5, 5)));
    assert_eq!(builds.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_scoped_layer_releases_its_service_after_its_last_use() {
    let log = Log::default();
    let release_log = Arc::clone(&log);
    let layer = Settings::layer_scoped(Effect::acquire_release(
        Effect::succeed(Settings { retries: 7 }),
        move |_, _| record(&release_log, "settings released"),
    ));
    let program = retries().zip_left(record(&log, "used")).provide(layer);

    assert_eq!(program.run().await.ok(), Some(7));
    assert_eq!(entries(&log), ["used", "settings released"]);
}
