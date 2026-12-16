//! Headless daemon diagnostics: bounded rolling logs, crash retention, and panic hook.

#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;

#[cfg(test)]
pub use harbor_diagnostics::RollingFileWriter;
pub use harbor_diagnostics::{
    DEFAULT_MAX_CRASH_FILES, DEFAULT_MAX_LOG_BYTES, DEFAULT_MAX_ROTATED_LOGS, DiagnosticsProfile,
};
use tracing_appender::non_blocking::WorkerGuard;

const SERVER_PROFILE: DiagnosticsProfile = DiagnosticsProfile {
    log_file_name: "harbor-server.log",
    crash_file_prefix: "crash-server-",
    report_header: "Harbor Server Crash Report",
    service_name: "harbor-server",
    version: env!("CARGO_PKG_VERSION"),
};

static ACTIVE_LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
static CRASH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Resolves Harbor server's log directory (`cwd` in debug builds, `~/.harbor/` in release builds).
pub fn resolve_log_dir() -> Result<PathBuf, String> {
    harbor_diagnostics::resolve_log_dir()
}

/// Returns the active log directory recorded during tracing initialization, if writable.
pub fn active_log_dir() -> Option<PathBuf> {
    harbor_diagnostics::active_log_dir(&ACTIVE_LOG_DIR)
}

/// Initializes size-bounded rolling JSON logging to `harbor-server.log` and records the log dir.
pub fn init_tracing() -> WorkerGuard {
    harbor_diagnostics::init_tracing(&SERVER_PROFILE, &ACTIVE_LOG_DIR)
}

#[cfg(test)]
fn init_tracing_with_dir(
    dir_result: Result<PathBuf, String>,
) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
    harbor_diagnostics::init_tracing_with_dir(&SERVER_PROFILE, dir_result)
}

/// Installs a headless panic hook that persists a redacted `crash-server-*.log` record.
///
/// Never displays a blocking modal dialog so daemon panics exit cleanly and surface
/// disconnect state to attached frontends.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let (location, payload) = harbor_diagnostics::format_panic_info(info);
        let summary = format!("Unhandled server panic at {location}");
        let details = format!("location: {location}\nmessage: {payload}");
        tracing::error!(%location, panic = %payload, "unhandled harbor-server panic");
        if let Some(dir) = active_log_dir() {
            let _ = persist_crash_record_in_dir(
                &dir,
                "panic",
                &summary,
                &details,
                DEFAULT_MAX_CRASH_FILES,
            );
        }
        previous(info);
    }));
}

/// Persists a bounded, redacted crash record in `dir` and prunes older `crash-server-*.log` files.
pub fn persist_crash_record_in_dir(
    dir: &Path,
    category: &str,
    summary: &str,
    details: &str,
    max_files: usize,
) -> Option<PathBuf> {
    harbor_diagnostics::persist_crash_record_in_dir(
        &SERVER_PROFILE,
        &CRASH_SEQUENCE,
        dir,
        category,
        summary,
        details,
        max_files,
    )
}

#[cfg(test)]
mod tests;
