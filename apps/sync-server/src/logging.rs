//! Structured logging for sync server.
//! Env: RUST_LOG, NISABA_SYNC_LOG (file path), NISABA_SYNC_LOG_JSON (1 = JSON format).

use tracing_subscriber::{
    fmt::{self, format::FmtSpan},
    layer::SubscriberExt,
    util::SubscriberInitExt,
    EnvFilter,
};

pub fn init() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "nisaba_sync_server=info,tower_http=info".into());

    let json = std::env::var("NISABA_SYNC_LOG_JSON").map_or(false, |v| v == "1" || v.eq_ignore_ascii_case("true"));
    let log_path = std::env::var("NISABA_SYNC_LOG").ok();

    if let Some(path) = log_path {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("Failed to open log file");
        let (non_blocking, _guard) = tracing_appender::non_blocking(file);
        if json {
            tracing_subscriber::registry()
                .with(filter)
                .with(
                    fmt::layer()
                        .json()
                        .with_span_list(true)
                        .with_current_span(true)
                        .with_writer(non_blocking)
                        .with_target(true),
                )
                .init();
        } else {
            tracing_subscriber::registry()
                .with(filter)
                .with(
                    fmt::layer()
                        .with_span_events(FmtSpan::CLOSE)
                        .with_writer(non_blocking)
                        .with_target(true),
                )
                .init();
        }
        std::mem::forget(_guard);
    } else if json {
        tracing_subscriber::registry()
            .with(filter)
            .with(
                fmt::layer()
                    .json()
                    .with_span_list(true)
                    .with_current_span(true)
                    .with_target(true),
            )
            .init();
    } else {
        tracing_subscriber::registry()
            .with(filter)
            .with(fmt::layer().with_span_events(FmtSpan::CLOSE).with_target(true))
            .init();
    }
}
