use std::time::Duration;

use effect_std::{Cause, Effect, Effectful, Exit, LogLevel, LogMessage, RunError};

use crate::support::{Observed, Plain, on_child, start};

#[tokio::test]
async fn log_sends_an_info_entry_with_the_logging_fiber_and_its_clock_time() {
    let observed = Observed::new();
    let logging: Plain<()> =
        Effect::sleep(Duration::from_millis(1500)).zip_right(Effect::log("cart loaded"));

    let child = observed.run(on_child(logging)).await.ok().map(|(id, _)| id);

    let entries = observed.logger.entries();
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry.level(), LogLevel::Info);
    assert_eq!(entry.message(), "cart loaded");
    assert_eq!(Some(entry.fiber_id()), child);
    assert_eq!(entry.timestamp(), start() + Duration::from_millis(1500));
    assert_eq!(entry.cause(), None);
    assert!(entry.annotations().is_empty());
    assert!(entry.spans().is_empty());
}

#[tokio::test]
async fn a_logged_cause_is_rendered_on_the_entry() {
    let observed = Observed::new();
    let cause = Cause::fail("timeout");
    let rendered = cause.pretty();
    let failing: Plain<u8, &str> =
        Effect::fail("timeout").tap_cause(|cause| Effect::log_error(cause));
    let reported: Plain<()> = Effect::log_warning(LogMessage::new("retrying").with_cause(&cause));

    assert!(matches!(observed.run(failing).await, Err(RunError::Fail("timeout"))));
    assert_eq!(observed.run(reported).await.ok(), Some(()));

    let logged: Vec<_> = observed
        .logger
        .entries()
        .iter()
        .map(|entry| (entry.level(), entry.message().to_owned(), entry.cause().map(str::to_owned)))
        .collect();
    let rendered = Some(rendered.trim_end().to_owned());
    assert_eq!(
        logged,
        vec![
            (LogLevel::Error, String::new(), rendered.clone()),
            (LogLevel::Warning, String::from("retrying"), rendered),
        ]
    );
}

#[tokio::test]
async fn an_empty_cause_reports_nothing() {
    let observed = Observed::new();
    let logging: Plain<()> =
        Effect::log(LogMessage::new("done").with_cause(&Cause::<&str>::empty()));

    assert_eq!(observed.run(logging).await.ok(), Some(()));
    assert_eq!(observed.logger.entries().first().and_then(|entry| entry.cause()), None);
}

#[tokio::test]
async fn logging_fits_into_effects_of_any_failure_type_and_environment() {
    fn checkout<R: 'static>() -> Effect<u32, String, R> {
        Effect::generator(|y| async move {
            y.run(Effect::log("checking out")).await;
            y.run(Effect::log_info(format!("{} items", 3))).await;
            Ok(7)
        })
    }
    let observed = Observed::new();

    assert_eq!(observed.run(checkout()).await.ok(), Some(7));
    assert_eq!(observed.logger.messages(), ["checking out", "3 items"]);
}

#[tokio::test]
async fn a_panicking_logger_is_a_defect_of_the_logging_fiber() {
    struct Panicking;
    impl effect_std::Logger for Panicking {
        fn log(&self, _entry: &effect_std::LogEntry) {
            panic!("the logger broke");
        }
    }
    let context = effect_std::Context::empty()
        .with_reference::<effect_std::references::Logger>(std::sync::Arc::new(Panicking));
    let logging: Plain<Exit<(), std::convert::Infallible>> =
        Effect::<(), _>::log("hello").provide_context(context).exit();

    let exit = logging.run().await.ok();
    assert!(exit.is_some_and(|exit| exit.has_defect()));
}
