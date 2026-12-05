use std::time::Duration;

use effect_std::{Cause, Defect, Effect, Effectful, LogMessage};

use crate::support::{Observed, Plain};

#[tokio::test]
async fn an_entry_displays_as_one_logfmt_line() {
    let observed = Observed::new();
    let program: Plain<()> = Effect::sleep(Duration::from_millis(12))
        .zip_right(Effect::log("cart loaded"))
        .with_log_span("checkout")
        .annotate_logs("request", 42)
        .annotate_logs("user", "Ada Lovelace");

    assert_eq!(observed.run(program).await.ok(), Some(()));
    let entry = &observed.logger.entries()[0];
    assert_eq!(
        entry.to_string(),
        format!(
            "timestamp=2026-11-30T19:59:39.440Z level=INFO fiber={} message=\"cart loaded\" \
             checkout=12ms request=42 user=\"Ada Lovelace\"",
            entry.fiber_id()
        )
    );
}

#[tokio::test]
async fn a_cause_stays_on_the_line_and_an_empty_message_is_omitted() {
    let observed = Observed::new();
    let cause = Cause::fail("a").combine(Cause::die(Defect::new("b")));
    let program: Plain<()> = Effect::log_error(LogMessage::new("load failed").with_cause(&cause))
        .zip_right(Effect::log_warning(&cause));

    assert_eq!(observed.run(program).await.ok(), Some(()));
    let lines: Vec<String> = observed.logger.entries().iter().map(ToString::to_string).collect();
    assert!(lines.iter().all(|line| !line.contains('\n')), "{lines:?}");
    assert!(lines[0].contains(r#" level=ERROR "#), "{}", lines[0]);
    assert!(
        lines[0].contains(r#" message="load failed" cause="Fail: \"a\"\nDie: b"#),
        "{}",
        lines[0]
    );
    assert!(!lines[1].contains("message="), "{}", lines[1]);
    assert!(lines[1].contains(r#" cause="Fail: \"a\"\nDie: b"#), "{}", lines[1]);
}
