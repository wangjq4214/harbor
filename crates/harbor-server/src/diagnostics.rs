//! Headless daemon diagnostics: bounded rolling logs, crash retention, and panic hook.

#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};

pub use harbor_diagnostics::DEFAULT_MAX_CRASH_FILES;
#[cfg(test)]
pub use harbor_diagnostics::RollingFileWriter;
use harbor_diagnostics::{DiagnosticsContext, DiagnosticsProfile, WorkerGuard};

static CONTEXT: DiagnosticsContext = DiagnosticsContext::new(DiagnosticsProfile {
    log_file_name: "harbor-server.log",
    crash_file_prefix: "crash-server-",
    report_header: "Harbor Server Crash Report",
    service_name: "harbor-server",
    version: env!("CARGO_PKG_VERSION"),
});

/// Returns the active log directory recorded during tracing initialization, if writable.
pub fn active_log_dir() -> Option<PathBuf> {
    CONTEXT.active_log_dir()
}

/// Initializes size-bounded rolling JSON logging to `harbor-server.log` and records the log dir.
pub fn init_tracing() -> WorkerGuard {
    CONTEXT.init_tracing()
}

#[cfg(test)]
fn init_tracing_with_dir(
    dir_result: Result<PathBuf, String>,
) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
    CONTEXT.init_tracing_with_dir(dir_result)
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
    CONTEXT.persist_crash_record_in_dir(dir, category, summary, details, max_files)
}

#[cfg(test)]
mod tests;
