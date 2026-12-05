use effect_std::{Context, Effect, Effectful, LogEntry, LogLevel, references::MinimumLogLevel};

use crate::support::{Observed, Plain};

/// Logs one entry with each logging effect, its message naming the effect.
fn every_level() -> Plain<()> {
    Effect::log_debug("debug")
        .zip_right(Effect::log("log"))
        .zip_right(Effect::log_info("info"))
        .zip_right(Effect::log_warning("warning"))
        .zip_right(Effect::log_error("error"))
        .zip_right(Effect::log_fatal("fatal"))
}

const ALL: [&str; 6] = ["debug", "log", "info", "warning", "error", "fatal"];

#[tokio::test]
async fn each_logging_effect_logs_at_its_level() {
    let observed = Observed::new();
    assert_eq!(
        observed.run(every_level().locally::<MinimumLogLevel>(LogLevel::All)).await.ok(),
        Some(())
    );

    let levels: Vec<LogLevel> = observed.logger.entries().iter().map(LogEntry::level).collect();
    assert_eq!(
        levels,
        [
            LogLevel::Debug,
            LogLevel::Info,
            LogLevel::Info,
            LogLevel::Warning,
            LogLevel::Error,
            LogLevel::Fatal,
        ]
    );
}

#[tokio::test]
async fn entries_below_the_minimum_level_never_reach_the_logger() {
    let expected: [(LogLevel, &[&str]); 8] = [
        (LogLevel::All, &ALL),
        (LogLevel::Trace, &ALL),
        (LogLevel::Debug, &ALL),
        (LogLevel::Info, &["log", "info", "warning", "error", "fatal"]),
        (LogLevel::Warning, &["warning", "error", "fatal"]),
        (LogLevel::Error, &["error", "fatal"]),
        (LogLevel::Fatal, &["fatal"]),
        (LogLevel::None, &[]),
    ];
    for (minimum, logged) in expected {
        let observed = Observed::new();
        let program = every_level().locally::<MinimumLogLevel>(minimum);

        assert_eq!(observed.run(program).await.ok(), Some(()));
        assert_eq!(observed.logger.messages(), logged, "with minimum level {minimum}");
    }
}

#[tokio::test]
async fn the_default_minimum_level_is_info() {
    let observed = Observed::new();

    assert_eq!(Context::empty().reference::<MinimumLogLevel>(), LogLevel::Info);
    assert_eq!(observed.run(every_level()).await.ok(), Some(()));
    assert_eq!(observed.logger.messages(), ["log", "info", "warning", "error", "fatal"]);
}
